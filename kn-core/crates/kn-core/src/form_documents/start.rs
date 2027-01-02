//! Starting a form (kn-dev spec p6/17 R7–R11, R29): the checks in the contract's order, the
//! revision a version's first start pins, the row. The route and the flow tool `form.start` share
//! [`prepare`] and [`store_in`].

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use bytes::Bytes;
use core_api::Gate as _;
use core_api::error::ApiError;
use core_authz::records::{Identity, RecordCaller};
use core_documents::forms::layout::{self, Drawing};
use core_documents::forms::{self, FORM_TEMPLATES, Form, Mode, content, hook};
use core_documents::templates::Model;
use core_metadata::store::Tx;
use core_settings::api::RequestHead;
use core_wasm::render::RenderKind;
use kn_db::{TenantScope, TenantTx};
use kn_jsonapi::ErrorObject;
use kn_service::RequestId;
use kn_settings::View;
use serde_json::{Map, Value, json};
use tokio::time::Instant;
use uuid::Uuid;

use super::resolve::{self, identity_of, in_window, people};
use super::store::{self, FormRow, NewForm, NewRevision};
use super::{
    FORM_DOCUMENTS, Forms, Request, START_FORM_DOCUMENTS, codes, db, events, layouts, not_found, render,
    signer_unavailable, template_unavailable,
};
use crate::documents::access::{self, Reader};
use crate::documents::{DocumentSettings, generate};
use crate::form_documents::seal::{self, Sealer};

/// A template as it is now.
pub(crate) struct Template {
    pub(crate) item: Map<String, Value>,
    pub(crate) id: Uuid,
    pub(crate) version: i32,
    /// What its save kept of a layout, read in the snapshot the version is read in (kn-dev spec
    /// p6/18 R17).
    pub(crate) drawing: Option<Drawing>,
}

/// The template `key` and the tenant's collections. With `usable`, one that is inactive, of
/// another collection or whose `permission` the caller lacks is `422`, like a missing one.
pub(crate) async fn template(
    state: &Forms,
    caller: &RecordCaller,
    tx: &mut TenantTx<'_>,
    key: &str,
    collection: Option<&str>,
    usable: bool,
) -> Result<(Template, Model), ApiError> {
    let records = &state.documents.records;
    let registry = records.engine().pipeline().registry();
    let templates = registry
        .get(FORM_TEMPLATES)
        .ok_or_else(|| ApiError::internal(&"the form-templates collection is missing"))?;
    let item = core_metadata::store::find_by(&mut Tx::Tenant(tx), templates, "key", &json!(key))
        .await
        .map_err(ApiError::from)?
        .into_iter()
        .next()
        .ok_or_else(template_unavailable)?;
    let text = |name: &str| item.get(name).and_then(Value::as_str);
    let active = item.get("active").and_then(Value::as_bool) == Some(true);
    let other = collection.is_some_and(|collection| text("collection") != Some(collection));
    if usable && !active || other {
        return Err(template_unavailable());
    }
    if usable
        && let Some(permission) = text("permission")
        && !records.gate().permission_result(caller, permission)?
    {
        return Err(template_unavailable());
    }
    let id = text("id")
        .and_then(|id| Uuid::try_parse(id).ok())
        .ok_or_else(|| ApiError::internal(&"a template without its id"))?;
    let model = Model::load(registry, &mut Tx::Tenant(tx))
        .await
        .map_err(ApiError::from)?;
    let row = core_metadata::history::collection_row_id(&mut Tx::Tenant(tx), FORM_TEMPLATES)
        .await
        .map_err(ApiError::from)?;
    let version = match row {
        Some(row) => crate::documents::store::template_version(tx, row, id)
            .await
            .map_err(db)?,
        None => 1,
    };
    let drawing = match layout::of(&item) {
        Some(_) => store::drawing(tx, id).await.map_err(db)?,
        None => None,
    };
    let template = Template {
        item,
        id,
        version,
        drawing,
    };
    Ok((template, model))
}

/// Who starts a form, and where.
pub(crate) struct Starter<'a> {
    pub(crate) state: &'a Forms,
    pub(crate) identity: &'a Identity,
    pub(crate) scope: &'a TenantScope,
    pub(crate) limits: &'a DocumentSettings,
    pub(crate) view: &'a View,
    pub(crate) deadline: Instant,
    pub(crate) slug: &'a str,
    pub(crate) request: Uuid,
    pub(crate) flow_run: Option<Uuid>,
}

/// A form every check admits, waiting for its transaction.
pub(crate) struct Ready {
    id: Uuid,
    org_node: Uuid,
    template: Template,
    label: String,
    collection: String,
    record: Uuid,
    pub(crate) signer: Uuid,
    /// Who the start is audited as, for a flow's step.
    pub(crate) actor: core_metadata::Actor,
    answers: Vec<u8>,
    user: Uuid,
    via: Option<Uuid>,
    flow_run: Option<Uuid>,
    /// `None` when a form was already started with this version.
    revision: Option<NewRevision>,
}

/// A started form, or the open one that is already there (R10).
pub(crate) enum Stored {
    Created(Box<FormRow>),
    Open(Option<Box<FormRow>>),
}

/// R8's first check: a user who holds `START_FORM_DOCUMENTS`.
fn may_start(state: &Forms, caller: &RecordCaller) -> Result<(), ApiError> {
    if state
        .documents
        .records
        .gate()
        .permission_result(caller, START_FORM_DOCUMENTS)?
    {
        Ok(())
    } else {
        Err(ApiError::forbidden("start", FORM_DOCUMENTS))
    }
}

/// Every check of R8, R9 and R11, and the version's revision when this is its first start; no
/// transaction stays open. `admit` is the caller's own check of the template (a flow's access).
pub(crate) async fn prepare(
    starter: &Starter<'_>,
    key: &str,
    collection: Option<&str>,
    record: &str,
    admit: impl FnOnce(&Model, &Map<String, Value>) -> Result<(), ApiError>,
) -> Result<Ready, ApiError> {
    let Starter {
        state,
        identity,
        scope,
        view,
        deadline,
        slug,
        request,
        flow_run,
        ..
    } = *starter;
    let records = &state.documents.records;
    let gate = records.gate();
    let mut tx = records
        .db()
        .begin_tenant_read(scope, gate.binding(identity))
        .await
        .map_err(|e| ApiError::internal(&e))?;
    tx.bound_statements(Some(deadline))
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let caller = gate.caller(identity, &mut tx).await?;
    let (user, via) = access::user_of(&caller)?;
    let actor = gate.actor(&caller).ok_or_else(ApiError::unauthorized)?;
    may_start(state, &caller)?;
    let (template, model) = template(state, &caller, &mut tx, key, collection, true).await?;
    admit(&model, &template.item)?;
    let form = Form::of(&template.item).map_err(|_| template_unavailable())?;
    let collection = form.collection.clone();
    let record = generate::resolve_record(&state.documents, &mut tx, &collection, record).await?;
    let reader = Reader {
        gate,
        caller: &caller,
        engine: access::engine_of(records, identity, &caller),
    };
    if !super::record_readable(&reader, &mut tx, &collection, record).await? {
        return Err(not_found());
    }
    let pinned = store::has_revision(&mut tx, template.id, template.version)
        .await
        .map_err(db)?;
    drop(tx);

    let (item, source) = layouts::started(&template, view)?;
    let definition = forms::pin(&model, &item).map_err(|_| template_unavailable())?;
    let form = Form::of(&definition).map_err(|_| template_unavailable())?;
    let found = people(state, scope, deadline, &definition, &collection, record)
        .await?
        .ok_or_else(not_found)?;
    let signer = found.signer.ok_or_else(signer_unavailable)?;
    let as_signer = identity_of(state, scope, signer, signer.at).ok_or_else(signer_unavailable)?;
    let empty = Map::new();
    let resolved = resolve::resolve(resolve::Source {
        state,
        identity: &as_signer,
        scope,
        view,
        deadline,
        slug,
        request,
        item: &definition,
        collection: &collection,
        record,
        answers: &empty,
    })
    .await?;
    // A signer who cannot read the record can read no locked value, and could never sign.
    let Some(resolved) = resolved else {
        return Err(cannot_read(&[]));
    };
    let bound = |name: &str| template.item.get(name).and_then(Value::as_str);
    if !in_window(bound("availableFrom"), bound("availableUntil"), &resolved.place.zone) {
        return Err(template_unavailable());
    }
    let locked: Vec<&str> = form
        .fields
        .iter()
        .filter(|f| f.mode == Mode::Locked && resolved.unavailable.contains(&f.name))
        .map(|f| f.name.as_str())
        .collect();
    if !locked.is_empty() {
        return Err(cannot_read(&locked));
    }

    let revision = if pinned {
        None
    } else {
        Some(first_revision(starter, &template, &definition, &form, source).await?)
    };
    let id = Uuid::now_v7();
    let sealer = Sealer::new(&state.documents, scope.id())?;
    sealer.ready().await?;
    let answers = sealer.seal(seal::ANSWERS, id, b"{}")?;
    Ok(Ready {
        id,
        org_node: found.node,
        label: form.label.clone(),
        template,
        collection,
        record,
        signer: signer.user,
        actor,
        answers,
        user,
        via,
        flow_run,
        revision,
    })
}

/// `422 FORM_SIGNER_CANNOT_READ`, one error per locked field.
fn cannot_read(fields: &[&str]) -> ApiError {
    let one = |field: Option<&str>| {
        let error = ErrorObject::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            codes::SIGNER_CANNOT_READ,
            "the signer cannot read what this form shows",
        );
        match field {
            Some(field) => error.with_meta("field", json!(field)),
            None => error,
        }
    };
    let errors = if fields.is_empty() {
        vec![one(None)]
    } else {
        fields.iter().map(|field| one(Some(field))).collect()
    };
    ApiError::from_objects(StatusCode::UNPROCESSABLE_ENTITY, errors)
}

/// What the first start of a version keeps (R7): its definition, its source, the blank form.
async fn first_revision(
    starter: &Starter<'_>,
    template: &Template,
    definition: &Map<String, Value>,
    form: &Form,
    source: layouts::Source,
) -> Result<NewRevision, ApiError> {
    let Starter {
        state,
        scope,
        limits,
        view,
        deadline,
        ..
    } = *starter;
    let layouts::Source { bytes: source, pages } = source;
    let pages = match pages {
        Some(pages) => pages,
        None => render::inspect(state, scope.id(), view, limits, source.clone())
            .await?
            .map_err(|problem| match problem {
                hook::SourceProblem::Busy => generate::busy(),
                hook::SourceProblem::Unreadable => template_unavailable(),
            })?
            .pages
            .iter()
            .map(|page| (page.width, page.height))
            .collect(),
    };
    let output = render::draw(
        state,
        render::Draw {
            tenant: scope.id(),
            view,
            limits,
            deadline,
            kind: RenderKind::Preview,
            source: source.clone(),
            items: content::blank_items(form),
            signature: None,
            item: definition,
            locale: "en_US".to_owned(),
            now: generate::now_in(&jiff::tz::TimeZone::UTC),
            title: form.label.clone(),
            output: render::pdf_only(),
        },
    )
    .await
    .map_err(|(failure, limits)| generate::render_error(&failure, &limits))?;
    let (blank, _) = render::within(output, limits)?;
    Ok(NewRevision {
        template_id: template.id,
        template: form.key.clone(),
        version: template.version,
        definition: Value::Object(definition.clone()),
        source,
        blank,
        pages: pages.iter().map(|(width, height)| json!([width, height])).collect(),
    })
}

/// Stores `ready` in `tx`. On [`Stored::Open`] the caller rolls back: nothing of it is kept.
pub(crate) async fn store_in(tx: &mut TenantTx<'_>, ready: &Ready) -> Result<Stored, ApiError> {
    let key = ready
        .template
        .item
        .get("key")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let open = store::open_form(tx, key, &ready.collection, ready.record, ready.signer)
        .await
        .map_err(db)?;
    if let Some(open) = open {
        return Ok(Stored::Open(Some(Box::new(open))));
    }
    let revision = match &ready.revision {
        Some(new) => store::insert_revision(tx, new).await.map_err(db)?,
        // Its last form may have gone since, and the revision with it; a second try makes it.
        None => store::reuse_revision(tx, ready.template.id, ready.template.version)
            .await
            .map_err(db)?
            .ok_or_else(|| ApiError::busy("the form's template is changing; try again"))?,
    };
    let inserted = store::insert(
        tx,
        &NewForm {
            id: ready.id,
            org_node: ready.org_node,
            revision_id: revision,
            template_id: ready.template.id,
            template: key,
            template_version: ready.template.version,
            label: &ready.label,
            collection: &ready.collection,
            record: ready.record,
            signer: ready.signer,
            answers: &ready.answers,
            started_by: ready.user,
            actor_via: ready.via,
            flow_run: ready.flow_run,
        },
    )
    .await
    .map_err(db)?;
    if !inserted {
        let open = store::open_form(tx, key, &ready.collection, ready.record, ready.signer)
            .await
            .map_err(db)?;
        return Ok(Stored::Open(open.map(Box::new)));
    }
    let row = store::form(tx, ready.id, false)
        .await
        .map_err(db)?
        .ok_or_else(|| ApiError::internal(&"the started form is missing"))?;
    Ok(Stored::Created(Box::new(row)))
}

/// The details of `form-document.started`.
pub(crate) fn started(row: &FormRow, via: &str) -> Value {
    super::details(
        &row.template,
        &row.collection,
        row.record,
        json!({"templateVersion": row.template_version, "signer": row.signer.to_string(), "via": via}),
    )
}

/// `POST /{slug}/api/form-documents`.
pub(crate) async fn start(
    State(state): State<Forms>,
    request_id: RequestId,
    head: RequestHead,
    Path(slug): Path<String>,
    bytes: Bytes,
) -> Response {
    let ctx = core_api::records::context(request_id.clone(), &head, state.documents.records.settings());
    let answer = async {
        let request = Request::open(&state, &head, &request_id).await?;
        let mut data = super::data(&bytes, FORM_DOCUMENTS)?;
        let attributes = super::attributes(&mut data, &["template", "collection", "record"])?;
        let key = super::text(&attributes, "template")?;
        let collection = super::text(&attributes, "collection")?;
        let record = generate::record_text(&super::text(&attributes, "record")?)?;
        let starter = Starter {
            state: &state,
            identity: &request.identity,
            scope: &request.scope,
            limits: &request.limits,
            view: &request.view,
            deadline: request.deadline,
            slug: &request.slug,
            request: request.request(),
            flow_run: None,
        };
        let work = prepare(&starter, &key, Some(&collection), &record, |_, _| Ok(()));
        let ready = tokio::time::timeout_at(request.deadline, work)
            .await
            .map_err(|_| generate::timeout())??;
        let mut tx = request.tx(true).await?;
        let who = request.who(&mut tx).await?;
        let row = match store_in(&mut tx, &ready).await? {
            Stored::Created(row) => row,
            Stored::Open(open) => {
                let mut meta = Map::new();
                if let Some(open) = open {
                    meta.insert("formDocument".into(), json!(super::wire(FORM_DOCUMENTS, open.id)));
                }
                return Err(
                    super::conflict(codes::OPEN, "this person already has this form open for the record")
                        .with_meta(meta),
                );
            }
        };
        let pending = request
            .audit(&mut tx, &who, events::STARTED, row.id, &started(&row, "api"))
            .await?;
        request.commit(tx, vec![pending]).await?;
        let shown = super::read::show(&request, &who, &row, false).await?;
        Ok((row, shown.document(&slug)))
    }
    .await;
    crate::documents::no_store(match answer {
        Ok((row, body)) => super::located(
            super::tagged(ctx.document(StatusCode::CREATED, &body), row.revision),
            &format!("/{slug}/api/form-documents/{}", super::wire(FORM_DOCUMENTS, row.id)),
        ),
        Err(error) => ctx.error(error),
    })
}
