//! Form documents (kn-dev spec p6/17, `docs/documents.md` → Form documents): start a form from a
//! template for a record, let its signer fill, review and sign it, store the signed PDF as a
//! document and write the answers through the record entry. **Security path.**
//!
//! [`store`] is the only Rust that names the form tables, [`seal`] the only place that opens a
//! sealed column, [`resolve`] the only place that opens an encrypted field for a form (R32).

pub(crate) mod answer;
pub(crate) mod cascade;
pub(crate) mod read;
pub(crate) mod render;
pub(crate) mod resolve;
pub(crate) mod review;
pub(crate) mod seal;
pub(crate) mod setup;
pub(crate) mod sign;
pub(crate) mod start;
pub(crate) mod store;

use std::time::Duration;

use axum::extract::FromRef;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_api::Gate as _;
use core_api::error::ApiError;
use core_authz::records::{Identity, RecordCaller};
use core_settings::api::RequestHead;
use kn_db::{TenantScope, TenantTx};
use kn_jsonapi::{ErrorObject, Policy};
use kn_service::assertion::Amr;
use kn_service::{RequestId, Routes};
use kn_settings::View;
use serde_json::{Map, Value, json};
use tokio::time::Instant;
use uuid::Uuid;

use crate::app_registry::{self, AppRegistry};
use crate::documents::access::{self, Reader};
use crate::documents::{DocumentSettings, Documents, generate};
use store::FormRow;

/// A form document's type.
pub const FORM_DOCUMENTS: &str = "form-documents";
/// The type of what an app needs to draw a form.
pub const FORM_DEFINITIONS: &str = "form-definitions";
/// A review's type.
pub const FORM_REVIEWS: &str = "form-reviews";
/// A signature's type.
pub const FORM_SIGNATURES: &str = "form-signatures";
/// An inspection's type.
pub const INSPECTIONS: &str = "form-template-inspections";
/// A preview's type.
pub const PREVIEWS: &str = "form-template-previews";

const FORMS_PATH: &str = "/{slug}/api/form-documents";
const FORM_PATH: &str = "/{slug}/api/form-documents/{id}";
const BLANK_PATH: &str = "/{slug}/api/form-documents/{id}/blank";
const REVIEWS_PATH: &str = "/{slug}/api/form-reviews";
const REVIEW_PATH: &str = "/{slug}/api/form-reviews/{id}";
const REVIEW_FILE_PATH: &str = "/{slug}/api/form-reviews/{id}/file";
const SIGNATURE_PATH: &str = "/{slug}/api/form-reviews/{id}/signature";
const INSPECTIONS_PATH: &str = "/{slug}/api/form-template-inspections";
const PREVIEWS_PATH: &str = "/{slug}/api/form-template-previews";

/// `START_FORM_DOCUMENTS` (R8).
pub const START_FORM_DOCUMENTS: &str = "START_FORM_DOCUMENTS";

/// The error codes of the form routes (`docs/errors.md` → Form documents).
pub mod codes {
    /// `422`: no usable template of that key (R7, R8).
    pub const TEMPLATE_UNAVAILABLE: &str = "FORM_TEMPLATE_UNAVAILABLE";
    /// `422`: the signer path reaches no active person (R9).
    pub const SIGNER_UNAVAILABLE: &str = "FORM_SIGNER_UNAVAILABLE";
    /// `409`: the signer path reaches another person now (R9).
    pub const SIGNER_CHANGED: &str = "FORM_SIGNER_CHANGED";
    /// `422`: the signer cannot read a locked field's value (R11).
    pub const SIGNER_CANNOT_READ: &str = "FORM_SIGNER_CANNOT_READ";
    /// `409`: an open form of the same template, record and signer (R10).
    pub const OPEN: &str = "FORM_DOCUMENT_OPEN";
    /// `409`: a signed form never changes (R14, R34).
    pub const SIGNED: &str = "FORM_DOCUMENT_SIGNED";
    /// `422`: what keeps a form from being signed, all together (R15).
    pub const INCOMPLETE: &str = "FORM_INCOMPLETE";
    /// `409`: the review is over, or the challenge or digest is not its own (R19).
    pub const REVIEW_ENDED: &str = "FORM_REVIEW_ENDED";
    /// `422`: a record of the template's writes was refused (R22).
    pub const WRITE_REFUSED: &str = "FORM_WRITE_REFUSED";
    /// `403`: only the signer in person reviews and signs (R18).
    pub const NOT_ALLOWED: &str = "SIGNATURE_NOT_ALLOWED";
    /// `503`: the tenant key of purpose `documents` is not available (R31).
    pub const KEY_UNAVAILABLE: &str = "DOCUMENT_KEY_UNAVAILABLE";
    /// `412`: the `If-Match` is stale.
    pub const PRECONDITION_FAILED: &str = "PRECONDITION_FAILED";
    /// `428`: no `If-Match`.
    pub const PRECONDITION_REQUIRED: &str = "PRECONDITION_REQUIRED";
}

/// The audit events (R30).
pub(crate) mod events {
    pub(crate) const STARTED: &str = "form-document.started";
    pub(crate) const OPENED: &str = "form-document.opened";
    pub(crate) const ANSWERED: &str = "form-document.answered";
    pub(crate) const REVIEWED: &str = "form-document.reviewed";
    pub(crate) const SIGNED: &str = "form-document.signed";
    pub(crate) const WRITE_REFUSED: &str = "form-document.write-refused";
    pub(crate) const DELETED: &str = "form-document.deleted";
}

/// The routes' state.
#[derive(Clone)]
pub struct Forms {
    pub(crate) documents: Documents,
    pub(crate) apps: AppRegistry,
}

impl std::fmt::Debug for Forms {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Forms").finish_non_exhaustive()
    }
}

impl Forms {
    /// The state over the documents routes' own and the connected apps.
    pub fn new(documents: Documents, apps: AppRegistry) -> Self {
        Self { documents, apps }
    }
}

/// `GET /form-documents`: filters and cursor pages.
const LIST: Policy = Policy::new().filter().cursor();
/// `GET /form-documents/{id}`: `include=form`.
const ONE: Policy = Policy::new().include();

/// Adds the form routes.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    Forms: FromRef<S>,
{
    let none = &core_api::routes::NONE;
    routes
        .post_api(FORMS_PATH, none, start::start)
        .get_api(FORMS_PATH, &LIST, read::list)
        .get_api(FORM_PATH, &ONE, read::get)
        .patch_api(FORM_PATH, none, answer::answer)
        .delete_api(FORM_PATH, none, read::delete)
        // Not `get_api`: the answer is a PDF.
        .get(BLANK_PATH, read::blank)
        .post_api(REVIEWS_PATH, none, review::review)
        .get_api(REVIEW_PATH, none, review::get)
        .get(REVIEW_FILE_PATH, review::file)
        .post_api(SIGNATURE_PATH, none, sign::sign)
        .post_api(INSPECTIONS_PATH, none, setup::inspect)
        .post_api(PREVIEWS_PATH, none, setup::preview)
}

// ---- One request -----------------------------------------------------------------------------

/// One request: its verified identity and the tenant's limits.
pub(crate) struct Request<'a> {
    pub(crate) state: &'a Forms,
    pub(crate) head: &'a RequestHead,
    pub(crate) request_id: &'a RequestId,
    pub(crate) identity: Identity,
    pub(crate) scope: TenantScope,
    pub(crate) limits: DocumentSettings,
    pub(crate) view: View,
    pub(crate) slug: String,
    pub(crate) deadline: Instant,
}

/// Who asks.
pub(crate) struct Who {
    pub(crate) caller: RecordCaller,
    pub(crate) user: Uuid,
}

impl<'a> Request<'a> {
    /// The request of a signed-in user, under the documents deadline (R35).
    pub(crate) async fn open(
        state: &'a Forms,
        head: &'a RequestHead,
        request_id: &'a RequestId,
    ) -> Result<Self, ApiError> {
        let arrived = Instant::now();
        let records = &state.documents.records;
        let gate = records.gate();
        let identity = gate.identify(head).await?;
        if gate.subject(&identity).is_none() {
            return Err(ApiError::no_credential());
        }
        let scope = gate.scope(&identity);
        let (limits, view) = DocumentSettings::of(records.settings(), scope.id()).await;
        Ok(Self {
            state,
            head,
            request_id,
            identity,
            scope,
            deadline: arrived + limits.deadline,
            limits,
            view,
            slug: generate::slug_of(head),
        })
    }

    /// A transaction at the caller's binding.
    pub(crate) async fn tx(&self, write: bool) -> Result<TenantTx<'a>, ApiError> {
        let records = &self.state.documents.records;
        let binding = records.gate().binding(&self.identity);
        let db = records.db();
        let mut tx = if write {
            db.begin_tenant(&self.scope, binding).await
        } else {
            db.begin_tenant_read(&self.scope, binding).await
        }
        .map_err(|e| ApiError::internal(&e))?;
        tx.bound_statements(Some(self.deadline))
            .await
            .map_err(|e| ApiError::internal(&e))?;
        Ok(tx)
    }

    /// The caller as `tx` has them: an internal or a portal user.
    pub(crate) async fn who(&self, tx: &mut TenantTx<'_>) -> Result<Who, ApiError> {
        let caller = self.state.documents.records.gate().caller(&self.identity, tx).await?;
        let (user, _) = access::user_of(&caller)?;
        Ok(Who { caller, user })
    }

    pub(crate) fn reader<'r>(&'r self, who: &'r Who) -> Reader<'r> {
        let records = &self.state.documents.records;
        Reader {
            gate: records.gate(),
            caller: &who.caller,
            engine: access::engine_of(records, &self.identity, &who.caller),
        }
    }

    pub(crate) fn request(&self) -> Uuid {
        generate::request_of(self.request_id)
    }

    /// Commits `tx` with its events.
    pub(crate) async fn commit(
        &self,
        tx: TenantTx<'_>,
        pending: Vec<kn_outbox::PendingReceipt>,
    ) -> Result<(), ApiError> {
        self.state
            .documents
            .emitter
            .outbox()
            .commit(tx, pending)
            .await
            .map(|_| ())
            .map_err(|e| ApiError::internal(&e))
    }

    /// Enqueues audit event `name` on form `form` (R30).
    pub(crate) async fn audit(
        &self,
        tx: &mut TenantTx<'_>,
        who: &Who,
        name: &str,
        form: Uuid,
        details: &Value,
    ) -> Result<kn_outbox::PendingReceipt, ApiError> {
        self.audit_at(tx, who, name, form, details, None).await
    }

    /// [`Self::audit`] at the caller's own node and assignment, when `tx` is bound to another.
    pub(crate) async fn audit_at(
        &self,
        tx: &mut TenantTx<'_>,
        who: &Who,
        name: &str,
        form: Uuid,
        details: &Value,
        at: Option<(Uuid, Uuid)>,
    ) -> Result<kn_outbox::PendingReceipt, ApiError> {
        let documents = &self.state.documents;
        let gate = documents.records.gate();
        let actor = gate.actor(&who.caller).ok_or_else(ApiError::unauthorized)?;
        let agent = self.head.headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok());
        let ip = gate.client_ip(&self.identity);
        let client = (ip.is_some() || agent.is_some()).then(|| kn_audit::Client::new(ip, agent));
        let builder = core_metadata::audit::builder(name, &actor, Some(self.request_id.as_str()), client.as_ref());
        let builder = match at {
            Some((node, assignment)) => {
                let (actor, _) = core_metadata::audit::audit_actor(&actor);
                builder.actor(actor.at(node, Some(assignment)))
            }
            None => builder,
        };
        enqueue(documents, tx, builder, form, details).await
    }
}

/// Finishes `builder` on form `form` and enqueues it in `tx`.
pub(crate) async fn enqueue(
    documents: &Documents,
    tx: &mut TenantTx<'_>,
    builder: kn_audit::AuditEventBuilder,
    form: Uuid,
    details: &Value,
) -> Result<kn_outbox::PendingReceipt, ApiError> {
    let queue = documents
        .emitter
        .audit()
        .ok_or_else(|| ApiError::internal(&"form documents need the audit queue"))?;
    let event = builder
        .target(Some(kn_audit::Target::new("form-document", form.to_string(), None)))
        .details(details)
        .build()
        .map_err(|e| ApiError::from(core_metadata::audit::refused(e)))?;
    kn_audit::enqueue(queue, tx, event)
        .await
        .map_err(|e| ApiError::from(core_metadata::audit::refused(e)))
}

/// A database error.
pub(crate) fn db(e: sqlx::Error) -> ApiError {
    ApiError::internal(&e)
}

// ---- Who reads what (R28) --------------------------------------------------------------------

/// What a caller is to a form they may read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Standing {
    /// The person who fills and signs it.
    pub(crate) signer: bool,
    /// A reader of the record who holds the template's permission.
    pub(crate) staff: bool,
}

/// A path id as the stored one: a wire id or a UUID.
pub(crate) fn stored(kind: &str, text: &str) -> Option<Uuid> {
    core_model::prefixes::register()
        .stored(kind, text)
        .ok()
        .or_else(|| Uuid::try_parse(text).ok())
}

/// A register resource's wire id.
pub(crate) fn wire(kind: &str, id: Uuid) -> String {
    core_model::prefixes::register_wire(kind, id)
}

/// Whether the reader reads `record` of `collection`.
pub(crate) async fn record_readable(
    reader: &Reader<'_>,
    tx: &mut TenantTx<'_>,
    collection: &str,
    record: Uuid,
) -> Result<bool, ApiError> {
    let mut scopes = generate::ReadScopes::new(reader);
    let Some((collection, scope)) = scopes.get(tx, collection).await?.cloned() else {
        return Ok(false);
    };
    reader
        .engine
        .readable(tx, &collection, &scope, record)
        .await
        .map_err(ApiError::from)
}

/// R28 (a) for `row`: `None` is `404`.
pub(crate) async fn standing(
    request: &Request<'_>,
    who: &Who,
    tx: &mut TenantTx<'_>,
    row: &FormRow,
) -> Result<Option<Standing>, ApiError> {
    let gate = request.state.documents.records.gate();
    let permission = row.permission.as_deref().unwrap_or(START_FORM_DOCUMENTS);
    let staff = gate.permission_result(&who.caller, permission)?
        && record_readable(&request.reader(who), tx, &row.collection, row.record).await?;
    let standing = Standing {
        signer: who.user == row.signer,
        staff,
    };
    Ok((standing.signer || standing.staff).then_some(standing))
}

/// The form `id` and what the caller is to it; `404` otherwise.
pub(crate) async fn visible(
    request: &Request<'_>,
    who: &Who,
    tx: &mut TenantTx<'_>,
    id: Uuid,
    lock: bool,
) -> Result<(FormRow, Standing), ApiError> {
    let row = store::form(tx, id, lock).await.map_err(db)?.ok_or_else(not_found)?;
    let standing = standing(request, who, tx, &row).await?.ok_or_else(not_found)?;
    Ok((row, standing))
}

/// R18: the credential names the signer in person. The connected app that signs, if one does.
pub(crate) fn in_person(request: &Request<'_>) -> Result<Option<String>, ApiError> {
    let identity = &request.identity;
    let person = !identity.is_delegated() && !identity.is_service();
    signs_with(identity.assertion_amr(), person, identity.assertion_app(), |app| {
        app_registry::signs(request.state.apps.get(request.scope.id(), app))
    })
}

/// R18's rule on a credential: a session, or an app that `may_sign`; the app's client id.
fn signs_with(
    amr: Option<Amr>,
    person: bool,
    app: Option<&str>,
    may_sign: impl Fn(&str) -> bool,
) -> Result<Option<String>, ApiError> {
    match (amr, app) {
        (Some(Amr::Oidc), _) if person => Ok(None),
        (Some(Amr::App), Some(app)) if person && may_sign(app) => Ok(Some(app.to_owned())),
        _ => Err(not_allowed()),
    }
}

/// `403 SIGNATURE_NOT_ALLOWED` (R18).
pub(crate) fn not_allowed() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        codes::NOT_ALLOWED,
        "only the signer, signed in as themselves in an app that may sign documents, reviews and signs",
    )
}

// ---- Answers ---------------------------------------------------------------------------------

/// `404`: one answer for a form or review that does not exist or that the caller may not read.
pub(crate) fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "no such form")
}

pub(crate) fn conflict(code: &str, detail: &str) -> ApiError {
    ApiError::new(StatusCode::CONFLICT, code, detail)
}

/// `409 FORM_DOCUMENT_SIGNED`.
pub(crate) fn signed() -> ApiError {
    conflict(codes::SIGNED, "the form is signed; start a new one to change it")
}

/// `422 FORM_TEMPLATE_UNAVAILABLE`: one answer for every cause.
pub(crate) fn template_unavailable() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        codes::TEMPLATE_UNAVAILABLE,
        "this form cannot be used now",
    )
}

/// `422 FORM_SIGNER_UNAVAILABLE`: one answer for every cause.
pub(crate) fn signer_unavailable() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        codes::SIGNER_UNAVAILABLE,
        "the record names nobody who can sign this form",
    )
}

/// `409 FORM_SIGNER_CHANGED`.
pub(crate) fn signer_changed() -> ApiError {
    conflict(
        codes::SIGNER_CHANGED,
        "the record names another signer now; delete this form and start it again",
    )
}

/// The body's `/data`, of type `kind`.
pub(crate) fn data(bytes: &[u8], kind: &str) -> Result<Map<String, Value>, ApiError> {
    let invalid = |detail: &str| ApiError::new(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail);
    let mut document: Value = serde_json::from_slice(bytes).map_err(|_| invalid("the body is not a JSON document"))?;
    match document.pointer_mut("/data").map(Value::take) {
        Some(Value::Object(data)) if data.get("type").and_then(Value::as_str) == Some(kind) => Ok(data),
        Some(Value::Object(_)) => Err(conflict("TYPE_MISMATCH", &format!("the resource's type is {kind}"))),
        _ => Err(invalid("the body has no resource object")),
    }
}

/// The attributes of `data`, each of `allowed`.
pub(crate) fn attributes(data: &mut Map<String, Value>, allowed: &[&str]) -> Result<Map<String, Value>, ApiError> {
    let attributes = match data.remove("attributes") {
        Some(Value::Object(attributes)) => attributes,
        _ => Map::new(),
    };
    match attributes.keys().find(|name| !allowed.contains(&name.as_str())) {
        Some(name) => Err(generate::invalid(name, "unknownAttribute", "no such attribute")),
        None => Ok(attributes),
    }
}

/// The required text attribute `name`.
pub(crate) fn text(attributes: &Map<String, Value>, name: &str) -> Result<String, ApiError> {
    match attributes.get(name) {
        None | Some(Value::Null) => Err(generate::invalid(name, "required", &format!("{name} is required"))),
        Some(Value::String(value)) if !value.is_empty() => Ok(value.clone()),
        Some(_) => Err(generate::invalid(name, "type", &format!("{name} is a string"))),
    }
}

/// `micros` since the epoch as an RFC 3339 instant.
pub(crate) fn instant(micros: i64) -> String {
    jiff::Timestamp::from_microsecond(micros)
        .map(|t| t.to_string())
        .unwrap_or_default()
}

/// One `422 FORM_INCOMPLETE` error (R15).
pub(crate) fn incomplete(field: &str, reason: &str, rule: Option<(&str, &str)>) -> ErrorObject {
    use core_documents::forms::values::reasons;
    let detail = rule.map_or_else(
        || {
            match reason {
                reasons::REQUIRED => "this field is required",
                reasons::LENGTH => "the text is too long",
                reasons::PATTERN => "the text does not have the form's format",
                reasons::RANGE => "the value is out of range",
                reasons::OPTION => "the value is not one of the options",
                reasons::UNREADABLE => "you cannot read the value this field shows",
                reasons::OVERFLOW => "the text does not fit its box",
                _ => "the value does not fit this field",
            }
            .to_owned()
        },
        |(_, message)| message.to_owned(),
    );
    let mut meta = Map::new();
    meta.insert("field".into(), json!(field));
    meta.insert("reason".into(), json!(reason));
    if let Some((name, _)) = rule {
        meta.insert("rule".into(), json!(name));
    }
    ErrorObject::new(StatusCode::UNPROCESSABLE_ENTITY, codes::INCOMPLETE, detail).with_meta_map(meta)
}

/// Sets the form's `ETag`.
pub(crate) fn tagged(mut response: Response, revision: i32) -> Response {
    if let Ok(value) = HeaderValue::from_str(&format!("\"{revision}\"")) {
        response.headers_mut().insert(header::ETAG, value);
    }
    response
}

/// Sets `Location`.
pub(crate) fn located(mut response: Response, location: &str) -> Response {
    if let Ok(value) = HeaderValue::from_str(location) {
        response.headers_mut().insert(header::LOCATION, value);
    }
    response
}

/// `{template, collection, record}` of an audit event, with `more`.
pub(crate) fn details(template: &str, collection: &str, record: Uuid, more: Value) -> Value {
    let mut details = json!({"template": template, "collection": collection, "record": record.to_string()});
    if let (Some(details), Value::Object(more)) = (details.as_object_mut(), more) {
        details.extend(more);
    }
    details
}

/// A setting in whole seconds.
pub(crate) fn seconds(view: &View, key: &str, default: u64, min: u64, max: u64) -> Duration {
    Duration::from_secs(view.u64_or(key, default).clamp(min, max))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// R18: a session or a listed app signs; nothing else does, whatever else it claims.
    #[test]
    fn only_a_person_in_a_session_or_a_listed_app_signs() {
        let signs = |amr, person, app| signs_with(amr, person, app, |app| app == "listed");
        assert_eq!(signs(Some(Amr::Oidc), true, None).unwrap(), None);
        assert_eq!(
            signs(Some(Amr::App), true, Some("listed")).unwrap().as_deref(),
            Some("listed")
        );
        for (amr, person, app) in [
            (None, true, None),
            (Some(Amr::Oidc), false, None),
            (Some(Amr::App), true, None),
            (Some(Amr::App), true, Some("unlisted")),
            (Some(Amr::App), false, Some("listed")),
            (Some(Amr::Pat), true, Some("listed")),
            (Some(Amr::Service), true, Some("listed")),
            (Some(Amr::Delegated), true, Some("listed")),
            (Some(Amr::Impersonation), true, Some("listed")),
        ] {
            let error = signs(amr, person, app).err().unwrap();
            assert_eq!(error.status(), StatusCode::FORBIDDEN, "{amr:?}");
            assert_eq!(error.code(), codes::NOT_ALLOWED, "{amr:?}");
        }
    }
}
