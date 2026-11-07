//! `/api/me/<type>` (spec p2/22 P2; a security path): the caller's own personal rows. The server
//! sets the owner, which is never in a request or a response. Another user's id answers
//! `404 NOT_FOUND`. A signed-in caller needs no other permission: portal users and PATs count, as
//! on `/api/me/tokens`. A later personal type adds its routes here, over the same handlers.
//! `setting-values` is the exception: `core_settings::own` adds the definition's checks.

use axum::body::Bytes;
use axum::extract::{FromRef, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use core_api::body::{Target, sent};
use core_api::etag;
use core_metadata::menus::UI_MENUS;
use core_metadata::pipeline::Request;
use core_metadata::store::{self, Record, Tx};
use core_metadata::{Actor, Admissions, Pipeline, WriteError};
use core_model::Collection;
use core_settings::api::RequestHead;
use kn_jsonapi::{Document, LinkBuilder, Policy, Resource};
use kn_service::Routes;
use serde_json::Value;
use uuid::Uuid;

use crate::api::AuthzState;
use crate::caller::Caller;
use crate::error::{ApiError, enveloped};

/// The routes admit no query parameter.
static POLICY: Policy = Policy::NONE;

/// The audit fields of a served row, beside the type's own.
const SERVED_AUDIT: [&str; 2] = ["createdAt", "updatedAt"];

/// The routes of this module.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    AuthzState: FromRef<S>,
{
    routes
        .get_api("/{slug}/api/me/ui-menus", &POLICY, enveloped(list_menus))
        .post_api("/{slug}/api/me/ui-menus", &POLICY, enveloped(create_menu))
        .get_api("/{slug}/api/me/ui-menus/{id}", &POLICY, enveloped(get_menu))
        .patch_api("/{slug}/api/me/ui-menus/{id}", &POLICY, enveloped(update_menu))
        .delete_api("/{slug}/api/me/ui-menus/{id}", &POLICY, enveloped(delete_menu))
}

/// One caller's rows of one personal type.
struct Own<'a> {
    state: &'a AuthzState,
    caller: Caller,
    collection: &'a Collection,
    links: LinkBuilder,
}

impl<'a> Own<'a> {
    async fn new(state: &'a AuthzState, head: &RequestHead, kind: &str) -> Result<Self, ApiError> {
        let caller = state.auth.signed_in(head).await?;
        let collection = state
            .pipeline
            .registry()
            .get(kind)
            .ok_or_else(|| ApiError::internal(&format!("the {kind} collection is missing")))?;
        let links = LinkBuilder::new(&caller.tenant.slug);
        Ok(Self {
            state,
            caller,
            collection,
            links,
        })
    }

    fn owner(&self) -> Uuid {
        self.caller.principal.user_id
    }

    fn actor(&self) -> Actor {
        Actor::User {
            tenant_id: self.caller.tenant.id,
            user_id: self.owner(),
        }
    }

    fn pipeline(&self) -> Pipeline {
        self.state.pipeline.for_owner(self.owner())
    }

    fn self_link(&self, id: &str) -> String {
        self.links.path(&["me", self.collection.name(), id])
    }

    /// The row without its owner and without who wrote it.
    fn resource(&self, row: &Record) -> Result<Value, ApiError> {
        let id = row.get("id").and_then(Value::as_str).unwrap_or_default();
        let personal = self.collection.spec.personal_field.as_deref();
        let attributes = self
            .collection
            .fields
            .iter()
            .filter(|f| !f.spec.server_only && Some(f.name()) != personal)
            .filter(|f| !f.audit || SERVED_AUDIT.contains(&f.name()))
            .map(|f| (f.name().to_owned(), row.get(f.name()).cloned().unwrap_or(Value::Null)))
            .collect();
        Resource::new(self.collection.name(), id)
            .attributes(attributes)
            .self_link(self.self_link(id))
            .build()
            .map_err(|e| ApiError::internal(&e))
    }

    fn one(&self, row: &Record, status: StatusCode) -> Result<Response, ApiError> {
        let mut response = Document::resource(self.resource(row)?).render(status).into_response();
        if let Some(tag) = etag::header_of(row) {
            response.headers_mut().insert(header::ETAG, tag);
        }
        Ok(response)
    }

    fn not_found(&self) -> ApiError {
        WriteError::NotFound.into()
    }

    fn id(&self, id: &str) -> Result<Uuid, ApiError> {
        Uuid::parse_str(id).map_err(|_| self.not_found())
    }
}

/// `STALE_WRITE` (spec p1/08 R30), as the record routes answer it.
fn stale(if_match: Option<&str>, stored: &Record) -> Result<(), WriteError> {
    match if_match {
        Some(tag) if core_query::etag(stored).as_deref() != Some(tag) => Err(WriteError::Conflict {
            code: "STALE_WRITE",
            detail: core_query::engine::STALE_WRITE.to_owned(),
            meta: serde_json::Map::new(),
        }),
        _ => Ok(()),
    }
}

async fn list(own: &Own<'_>) -> Result<Response, ApiError> {
    let mut tx = own.state.db.begin_tenant(&own.caller.tenant.scope()).await?;
    let rows = store::list_owned(&mut Tx::Tenant(&mut tx), own.collection, own.owner()).await;
    let rows = match rows {
        Ok(rows) => rows,
        Err(error) => {
            tx.rollback().await?;
            return Err(error.into());
        }
    };
    tx.commit().await?;
    let data = rows
        .iter()
        .map(|row| own.resource(row))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Document::collection(data).render(StatusCode::OK).into_response())
}

async fn get(own: &Own<'_>, id: &str) -> Result<Response, ApiError> {
    let id = own.id(id)?;
    let mut tx = own.state.db.begin_tenant(&own.caller.tenant.scope()).await?;
    let rows = store::list_owned(&mut Tx::Tenant(&mut tx), own.collection, own.owner()).await;
    let rows = match rows {
        Ok(rows) => rows,
        Err(error) => {
            tx.rollback().await?;
            return Err(error.into());
        }
    };
    tx.commit().await?;
    let wanted = id.to_string();
    let row = rows
        .iter()
        .find(|row| row.get("id").and_then(Value::as_str) == Some(wanted.as_str()))
        .ok_or_else(|| own.not_found())?;
    own.one(row, StatusCode::OK)
}

async fn create(own: &Own<'_>, body: &Bytes) -> Result<Response, ApiError> {
    let sent = sent(body, Target::Create(own.collection.name()), own.collection)?;
    let mut tx = own.state.db.begin_tenant(&own.caller.tenant.scope()).await?;
    let actor = own.actor();
    let admissions = Admissions::closed_route(own.collection)?;
    let request = Request::caller(&actor, &admissions, None, None);
    let written = own
        .pipeline()
        .create(&mut Tx::Tenant(&mut tx), &request, own.collection, sent.attributes)
        .await;
    let written = match written {
        Ok(written) => written,
        Err(error) => {
            tx.rollback().await?;
            return Err(error.into());
        }
    };
    tx.commit().await?;
    let id = written.record.get("id").and_then(Value::as_str).unwrap_or_default();
    let mut response = own.one(&written.record, StatusCode::CREATED)?;
    if let Ok(location) = HeaderValue::from_str(&own.self_link(id)) {
        response.headers_mut().insert(header::LOCATION, location);
    }
    Ok(response)
}

async fn update(own: &Own<'_>, id: &str, head: &RequestHead, body: &Bytes) -> Result<Response, ApiError> {
    let sent = sent(body, Target::Update(own.collection.name(), id), own.collection)?;
    let id = own.id(id)?;
    let if_match = etag::if_match(&head.headers);
    let mut tx = own.state.db.begin_tenant(&own.caller.tenant.scope()).await?;
    let actor = own.actor();
    let admissions = Admissions::closed_route(own.collection)?;
    let request = Request::caller(&actor, &admissions, None, None);
    let written = own
        .pipeline()
        .update_if(
            &mut Tx::Tenant(&mut tx),
            &request,
            own.collection,
            id,
            sent.attributes,
            Default::default(),
            &|stored| stale(if_match.as_deref(), stored),
        )
        .await;
    let written = match written {
        Ok(written) => written,
        Err(error) => {
            tx.rollback().await?;
            return Err(error.into());
        }
    };
    tx.commit().await?;
    own.one(&written.record, StatusCode::OK)
}

async fn delete(own: &Own<'_>, id: &str, head: &RequestHead) -> Result<Response, ApiError> {
    let id = own.id(id)?;
    let if_match = etag::if_match(&head.headers);
    let mut tx = own.state.db.begin_tenant(&own.caller.tenant.scope()).await?;
    let actor = own.actor();
    let admissions = Admissions::closed_route(own.collection)?;
    let request = Request::caller(&actor, &admissions, None, None);
    let written = own
        .pipeline()
        .delete_if(
            &mut Tx::Tenant(&mut tx),
            &request,
            own.collection,
            id,
            false,
            &|stored| stale(if_match.as_deref(), stored),
        )
        .await;
    if let Err(error) = written {
        tx.rollback().await?;
        return Err(error.into());
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn list_menus(State(state): State<AuthzState>, head: RequestHead) -> Result<Response, ApiError> {
    list(&Own::new(&state, &head, UI_MENUS).await?).await
}

async fn create_menu(State(state): State<AuthzState>, head: RequestHead, body: Bytes) -> Result<Response, ApiError> {
    create(&Own::new(&state, &head, UI_MENUS).await?, &body).await
}

async fn get_menu(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    get(&Own::new(&state, &head, UI_MENUS).await?, &id).await
}

async fn update_menu(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
    body: Bytes,
) -> Result<Response, ApiError> {
    update(&Own::new(&state, &head, UI_MENUS).await?, &id, &head, &body).await
}

async fn delete_menu(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    delete(&Own::new(&state, &head, UI_MENUS).await?, &id, &head).await
}
