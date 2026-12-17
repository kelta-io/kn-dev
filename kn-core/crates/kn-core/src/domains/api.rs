//! `POST /{slug}/api/org-node-domain-checks` (R11) and the domains' routes.
//!
//! The check runs in three steps, so no transaction is open while DNS answers: **tx1** reads the
//! domain as the caller (`404` there is `400 reference` at `/data/relationships/domain`), admits
//! it as a `PATCH` (`403` without `MANAGE_DOMAINS`) and stamps R11's throttle (`429
//! RATE_LIMIT_EXCEEDED` with `Retry-After`); [`super::check::run`] reads DNS and writes the row
//! and its check; the answer is the generic read of the new check. The collection is read-only to
//! every other writer (the log collections' pattern), and its list and rows stay the generic
//! record routes.

use std::collections::BTreeSet;

use axum::body::Bytes;
use axum::extract::{FromRef, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_api::error::ApiError;
use core_api::{Context, Gate, Operation};
use core_metadata::WriteError;
use core_metadata::error::FieldError;
use core_metadata::store::{self as records, Tx};
use core_query::Fresh;
use kn_jsonapi::Source;
use kn_service::Routes;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{CHECKS, DOMAINS, check, internal, store};
use crate::vault::credential_test::created;

/// The checks' path.
pub const CHECKS_PATH: &str = "/{slug}/api/org-node-domain-checks";

/// The domains' routes' state.
#[derive(Clone)]
pub struct DomainsState {
    pub(crate) domains: super::Domains,
    pub(crate) records: core_api::RecordsState<core_authz::RecordGate>,
    pub(crate) emitter: core_outbox::Emitter,
    pub(crate) settings: kn_settings::Settings,
    pub(crate) token: kn_config::Secret<String>,
}

impl std::fmt::Debug for DomainsState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DomainsState").finish_non_exhaustive()
    }
}

/// Adds the check route and the internal registry routes (R18).
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    DomainsState: FromRef<S>,
{
    routes
        .get_api(CHECKS_PATH, &core_api::routes::LIST, list_checks)
        .post_api(CHECKS_PATH, &kn_jsonapi::Policy::NONE, create_check)
        .get(internal::LIST_PATH, internal::list)
        .get(internal::ONE_PATH, internal::one)
}

/// `GET /{slug}/api/org-node-domain-checks`: the generic log list (the static `POST` would
/// otherwise shadow it).
async fn list_checks(
    State(state): State<DomainsState>,
    request_id: kn_service::RequestId,
    head: core_settings::api::RequestHead,
    Path(slug): Path<String>,
) -> Response {
    core_api::records::list(
        State(state.records.clone()),
        request_id,
        head,
        Path((slug, CHECKS.to_owned())),
    )
    .await
}

async fn create_check(
    State(state): State<DomainsState>,
    request_id: kn_service::RequestId,
    head: core_settings::api::RequestHead,
    bytes: Bytes,
) -> Response {
    let ctx = core_api::records::context(request_id, &head, &state.settings);
    let mut response = match create(&state, &ctx, &head, &bytes).await {
        Ok(response) => response,
        Err(error) => ctx.error(error),
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// `400 reference` at `/data/relationships/domain` (R11, R35).
fn reference() -> ApiError {
    ApiError::from(WriteError::field(FieldError::new(
        "domain",
        "reference",
        "The domain is not one of the tenant's",
    )))
    .at_relationships(&BTreeSet::from(["domain".to_owned()]))
}

/// The domain a check document names; a missing one is `400 reference`.
fn parse(bytes: &[u8], prefixes: &core_model::Prefixes) -> Result<Uuid, ApiError> {
    let malformed = |pointer: &str| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "INVALID_PAYLOAD",
            format!("Malformed {CHECKS} document"),
        )
        .with_source(Source::Pointer(pointer.to_owned()))
    };
    let document: Value = serde_json::from_slice(bytes).map_err(|_| malformed("/data"))?;
    let data = document
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| malformed("/data"))?;
    if data.get("type").and_then(Value::as_str) != Some(CHECKS) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "TYPE_MISMATCH",
            format!("The resource type must be {CHECKS}"),
        )
        .with_source(Source::Pointer("/data/type".to_owned())));
    }
    if data
        .get("attributes")
        .is_some_and(|a| a.as_object().is_none_or(|a| !a.is_empty()))
    {
        return Err(malformed("/data/attributes"));
    }
    let Some(linkage) = document
        .pointer("/data/relationships/domain/data")
        .filter(|l| !l.is_null())
    else {
        return Err(reference());
    };
    if linkage.get("type").and_then(Value::as_str) != Some(DOMAINS) {
        return Err(malformed("/data/relationships/domain/data/type"));
    }
    linkage
        .get("id")
        .and_then(Value::as_str)
        .and_then(|id| prefixes.stored(DOMAINS, id).ok().or_else(|| Uuid::try_parse(id).ok()))
        .ok_or_else(reference)
}

async fn create(
    state: &DomainsState,
    ctx: &Context,
    head: &core_settings::api::RequestHead,
    bytes: &Bytes,
) -> Result<Response, ApiError> {
    let records_state = &state.records;
    let gate = records_state.gate();
    let identity = gate.identify(head).await?;
    let user = gate.subject(&identity);
    if user.is_none() {
        return Err(ApiError::no_credential());
    }
    let domain = parse(bytes, records_state.engine().pipeline().registry().prefixes())?;
    let scope = gate.scope(&identity);
    let db = records_state.db();
    let mut tx = db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-core:domains/api"))
        .await
        .map_err(|e| ApiError::internal(&e))?;
    gate.lock_caller(&identity, &mut tx).await?;
    let caller = gate.caller(&identity, &mut tx).await?;
    let engine = records_state
        .engine()
        .with_user_authorization(gate.authorization(&identity, &caller));
    let resolved = engine.resolve(&mut tx, DOMAINS, Fresh::Registry).await?;
    let collection = resolved.collection.clone();
    let agent = head
        .headers
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok());
    let ip = gate.client_ip(&identity);
    let client = (ip.is_some() || agent.is_some()).then(|| kn_audit::Client::new(ip, agent));
    // R11, R35: a domain the caller cannot see is `400 reference`; one it cannot change `403`.
    let read = gate.access(&caller, &mut tx, &collection, Operation::Read).await?;
    let id = records_state.wire_id(DOMAINS, domain);
    if let Err(error) = engine.get(&mut tx, &collection, &id, &read).await {
        let error = ApiError::from(error);
        return Err(if error.status() == StatusCode::NOT_FOUND {
            reference()
        } else {
            error
        });
    }
    core_api::records::admit_update(
        gate,
        &engine,
        &mut tx,
        &caller,
        &collection,
        &id,
        Some(ctx.request_id.as_str()),
        client.as_ref(),
    )
    .await?;
    let seconds = state.domains.clocks().min_interval.as_secs();
    if let Err(wait) = store::throttle(&mut tx, domain, seconds)
        .await
        .map_err(|e| ApiError::from(WriteError::Database(e)))?
    {
        return Err(ApiError::from(WriteError::Limited {
            code: "RATE_LIMIT_EXCEEDED",
            detail: "This domain was checked too recently; retry later".to_owned(),
            retry_after_secs: wait,
        }));
    }
    tx.commit().await.map_err(|e| ApiError::internal(&e))?;
    let checked = check::run(&state.domains, &state.emitter, &scope, domain, user)
        .await
        .map_err(|e| ApiError::internal(&e))?
        .ok_or_else(reference)?;
    let mut tx = db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-core:domains/api"))
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let checks = engine.resolve(&mut tx, CHECKS, Fresh::Registry).await?;
    let written = records::find(&mut Tx::Tenant(&mut tx), &checks.collection, checked.id, false)
        .await?
        .ok_or_else(|| ApiError::internal(&"a recorded domain check is missing"))?;
    let resource = core_metadata::resource::resource(&checks.collection, &written, &ctx.links)
        .map_err(|e| ApiError::internal(&e))?;
    tx.commit().await.map_err(|e| ApiError::internal(&e))?;
    Ok(created(ctx, json!({ "data": resource })))
}
