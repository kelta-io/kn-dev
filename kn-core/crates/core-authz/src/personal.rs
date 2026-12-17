//! `/api/me/<type>` (spec p2/22 P2; a security path): the caller's own personal rows. The server
//! sets the owner, which is never in a request or a response. Another user's id answers
//! `404 NOT_FOUND`. A signed-in caller needs no other permission: portal users and PATs count, as
//! on `/api/me/tokens`. A later personal type adds its routes here, over the same handlers:
//! `ui-menus` (spec p2/22) and `list-views` (spec p2/28, whose list takes
//! `filter[collectionId][eq]`). `setting-values` is the exception: `core_settings::own` adds the
//! definition's checks.

use axum::body::Bytes;
use axum::extract::{FromRef, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use core_api::body::{Target, sent};
use core_api::etag;
use core_metadata::menus::UI_MENUS;
use core_metadata::pipeline::Request;
use core_metadata::resource::resource_with;
use core_metadata::store::{self, Record, Tx};
use core_metadata::{Actor, Admissions, Pipeline, WriteError};
use core_model::Collection;
use core_settings::api::RequestHead;
use kn_jsonapi::{Document, LinkBuilder, Policy};
use kn_service::Routes;
use serde_json::Value;
use uuid::Uuid;

use crate::api::AuthzState;
use crate::caller::Caller;
use crate::error::{ApiError, enveloped};
use crate::list_views::LIST_VIEWS;

/// The routes admit no query parameter.
static POLICY: Policy = Policy::NONE;

/// A list of a type with [`Filter`]s admits the filter family; the handler refuses any other.
static FILTERED: Policy = Policy::new().filter();

/// The one filter a personal type's list takes: `filter[<field>][eq]` (or `filter[<field>]`) on
/// a reference field.
struct Filter(&'static str);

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
        .get_api("/{slug}/api/me/list-views", &FILTERED, enveloped(list_views))
        .post_api("/{slug}/api/me/list-views", &POLICY, enveloped(create_view))
        .get_api("/{slug}/api/me/list-views/{id}", &POLICY, enveloped(get_view))
        .patch_api("/{slug}/api/me/list-views/{id}", &POLICY, enveloped(update_view))
        .delete_api("/{slug}/api/me/list-views/{id}", &POLICY, enveloped(delete_view))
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
            via: None,
            credential: Default::default(),
        }
    }

    fn pipeline(&self) -> Pipeline {
        self.state.pipeline.for_owner(self.owner())
    }

    fn self_link(&self, id: &str) -> String {
        self.links.path(&["me", self.collection.name(), id])
    }

    /// The row without its owner and without who wrote it; a reference is a relationship, as
    /// the record routes serve it.
    fn resource(&self, row: &Record) -> Result<Value, ApiError> {
        let id = row.get("id").and_then(Value::as_str).unwrap_or_default();
        let personal = self.collection.spec.personal_field.as_deref();
        let keep = |name: &str| {
            Some(name) != personal
                && self
                    .collection
                    .field(name)
                    .is_none_or(|f| !f.audit || SERVED_AUDIT.contains(&f.name()))
        };
        let mut resource = resource_with(self.collection, &self.links, keep, |name| row.get(name).cloned())
            .map_err(|e| ApiError::internal(&e))?;
        let wire_id = self.collection.prefixes.wire(self.collection.name(), id);
        resource["links"] = serde_json::json!({ "self": self.self_link(&wire_id) });
        Ok(resource)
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
        self.collection
            .prefixes
            .stored(self.collection.name(), id)
            .ok()
            .or_else(|| Uuid::try_parse(id).ok())
            .ok_or_else(|| self.not_found())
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

/// The value of `filter`'s one parameter in `head`'s query; any other parameter is `400`.
fn filtered(head: &RequestHead, filter: &Filter) -> Result<Option<String>, ApiError> {
    let Filter(field) = filter;
    let mut wanted = None;
    for (key, value) in url::form_urlencoded::parse(head.uri.query().unwrap_or_default().as_bytes()) {
        if key == format!("filter[{field}][eq]") || key == format!("filter[{field}]") {
            wanted = Some(value.into_owned());
        } else {
            return Err(ApiError::from(
                kn_jsonapi::ErrorObject::new(
                    StatusCode::BAD_REQUEST,
                    kn_jsonapi::INVALID_QUERY,
                    format!("Only filter[{field}][eq] filters this list"),
                )
                .with_source(kn_jsonapi::Source::Parameter(key.into_owned())),
            ));
        }
    }
    Ok(wanted)
}

async fn list(own: &Own<'_>) -> Result<Response, ApiError> {
    list_where(own, None).await
}

/// The caller's rows, those whose `field` holds `value` when one is given.
async fn list_where(own: &Own<'_>, wanted: Option<(&str, &str)>) -> Result<Response, ApiError> {
    let mut tx = own
        .state
        .db
        .begin_tenant(
            &own.caller.tenant.scope(),
            kn_db::NodeBinding::root("core-authz:personal"),
        )
        .await?;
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
        .filter(|row| wanted.is_none_or(|(field, value)| row.get(field).and_then(Value::as_str) == Some(value)))
        .map(|row| own.resource(row))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Document::collection(data).render(StatusCode::OK).into_response())
}

async fn get(own: &Own<'_>, id: &str) -> Result<Response, ApiError> {
    let id = own.id(id)?;
    let mut tx = own
        .state
        .db
        .begin_tenant(
            &own.caller.tenant.scope(),
            kn_db::NodeBinding::root("core-authz:personal"),
        )
        .await?;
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
    let mut tx = own
        .state
        .db
        .begin_tenant(
            &own.caller.tenant.scope(),
            kn_db::NodeBinding::root("core-authz:personal"),
        )
        .await?;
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
    let mut tx = own
        .state
        .db
        .begin_tenant(
            &own.caller.tenant.scope(),
            kn_db::NodeBinding::root("core-authz:personal"),
        )
        .await?;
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
    let mut tx = own
        .state
        .db
        .begin_tenant(
            &own.caller.tenant.scope(),
            kn_db::NodeBinding::root("core-authz:personal"),
        )
        .await?;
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

async fn list_views(State(state): State<AuthzState>, head: RequestHead) -> Result<Response, ApiError> {
    let own = Own::new(&state, &head, LIST_VIEWS).await?;
    let wanted = filtered(&head, &Filter("collectionId"))?.map(|value| {
        own.state
            .pipeline
            .stored_id("collections", &value)
            .map_or(value, |id| id.to_string())
    });
    list_where(&own, wanted.as_deref().map(|value| ("collectionId", value))).await
}

async fn create_view(State(state): State<AuthzState>, head: RequestHead, body: Bytes) -> Result<Response, ApiError> {
    create(&Own::new(&state, &head, LIST_VIEWS).await?, &body).await
}

async fn get_view(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    get(&Own::new(&state, &head, LIST_VIEWS).await?, &id).await
}

async fn update_view(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
    body: Bytes,
) -> Result<Response, ApiError> {
    update(&Own::new(&state, &head, LIST_VIEWS).await?, &id, &head, &body).await
}

async fn delete_view(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    delete(&Own::new(&state, &head, LIST_VIEWS).await?, &id, &head).await
}
