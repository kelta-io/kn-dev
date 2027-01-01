//! What kn-notify asks core for (kn-dev spec p11/06 R9, R19, R21; kn-protocol
//! `openapi/internal/reports.yaml`): a file of a message, at each attempt of its mail, and the stop
//! behind a mail's one-click button. **Security path.** Everything that let the message go is asked
//! again before its file does.

use axum::extract::{FromRef, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse as _, Response};
use bytes::Bytes;
use core_api::Gate as _;
use core_api::error::ApiError;
use kn_db::{NodeBinding, TenantId, TenantScope, TenantTx};
use kn_service::Routes;
use kn_settings::View;
use uuid::Uuid;

use super::super::contents::{EXPORT_RECORDS, Format};
use super::super::runs::fingerprint;
use super::super::{Definition, Records, files, internal, no_report, ready, zone_of};
use super::form::{Data, Recipient, What, domain};
use super::opening::{is_off, rights};
use super::recipients::{self, Who};
use super::sending::delivery_of;
use super::turns::{Delivery, Failed, Run, run_of};
use super::{DELIVERIES, MAX_RECIPIENTS, domains, store};
use crate::calculations::acting::{Unavailable, acting_at};
use crate::form_documents::seal::{REPORT_DELIVERY_PART, Sealer};
use crate::internal::InternalCalls;

const FILE: &str = "/internal/report-deliveries/{tenantId}/{id}/files/{part}";
const STOPS: &str = "/internal/report-schedule-stops";

pub(super) fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    Records: FromRef<S>,
    InternalCalls: FromRef<S>,
{
    routes.get(FILE, file).post(STOPS, stop)
}

/// Whom the mail goes to; absent for an address.
#[derive(serde::Deserialize)]
struct Asked {
    recipient: Option<Uuid>,
}

/// One answer for every no.
async fn file(
    State(state): State<Records>,
    State(calls): State<InternalCalls>,
    headers: HeaderMap,
    Path((tenant, id, part)): Path<(Uuid, Uuid, String)>,
    Query(Asked { recipient }): Query<Asked>,
) -> Response {
    if !kn_service::is_internal_caller(&headers, calls.token()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut response = match served(&state, tenant, id, &part, recipient).await {
        Ok((media_type, bytes)) => {
            let mut response = (StatusCode::OK, bytes).into_response();
            let headers = response.headers_mut();
            headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(media_type));
            headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
            response
        }
        Err(error) if error.status().is_server_error() => {
            tracing::warn!(code = error.code(), "a file of a report's message could not be read");
            StatusCode::SERVICE_UNAVAILABLE.into_response()
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    };
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn begin(state: &Records, tenant: TenantId) -> Result<TenantTx<'_>, ApiError> {
    let unknown = || ApiError::busy("the workspace is not known yet");
    let scope: TenantScope = state.gate().tenant_scope(tenant).ok_or_else(unknown)?;
    let binding = NodeBinding::root("kn-core:reports/schedules");
    let tx = state.db().begin_tenant(&scope, binding).await;
    tx.map_err(|error| ApiError::busy(&error.to_string()))
}

fn media_type(part: &str) -> Option<&'static str> {
    if part == "chart" {
        return Some("image/png");
    }
    Format::named(part).map(Format::media_type)
}

async fn served(
    state: &Records,
    tenant: Uuid,
    id: Uuid,
    part: &str,
    recipient: Option<Uuid>,
) -> Result<(&'static str, Bytes), ApiError> {
    let tenant = TenantId::from_uuid(tenant).map_err(|_| no_report())?;
    let media_type = media_type(part).ok_or_else(no_report)?;
    let settings = state.settings().tenant(tenant).await;
    let view = settings.map_err(|error| ApiError::busy(&error.to_string()))?;
    let (run, delivery, mark) = {
        let mut tx = begin(state, tenant).await?;
        let found = delivery_of(&mut tx, id).await.map_err(|error| internal(&error))?;
        let (run, delivery, mark) = found.ok_or_else(no_report)?;
        let run = run_of(&mut tx, run).await.map_err(|error| internal(&error))?;
        (run.ok_or_else(no_report)?, delivery, mark)
    };
    if delivery.user_id != recipient {
        return Err(no_report());
    }
    let what = still(state, tenant, &view, &run, &delivery).await?;
    if run.data() == Data::Own {
        unchanged(state, tenant, &view, &run, &delivery, (&what, &mark, part)).await?;
    }
    let (row, content): (Uuid, Vec<u8>) = {
        let mut tx = begin(state, tenant).await?;
        sqlx::query_as(
            "SELECT id, content FROM report_delivery_part WHERE tenant_id = $1 AND run_id = $2 AND part = $4 \
             AND delivery_id IS NOT DISTINCT FROM $3 AND expires_at > now()",
        )
        .bind(tx.tenant().as_uuid())
        .bind(run.id)
        .bind((run.data() == Data::Own).then_some(delivery.id))
        .bind(part)
        .fetch_optional(tx.conn())
        .await
        .map_err(|error| internal(&error))?
        .ok_or_else(no_report)?
    };
    let sealer = Sealer::of(state.engine(), tenant)?;
    let plain = sealer.open(REPORT_DELIVERY_PART, row, &content).await?;
    Ok((media_type, Bytes::copy_from_slice(plain.expose())))
}

fn refused(why: Failed) -> ApiError {
    match why {
        Failed::Again(error) => ApiError::busy(&error),
        Failed::Budget => ApiError::busy("later"),
        Failed::For(_) => no_report(),
    }
}

/// What the message is sent on, when it still may be: its schedule stands, its owner may send it,
/// and the one who gets it is there, did not stop it and is one of those it names.
async fn still(
    state: &Records,
    tenant: TenantId,
    view: &View,
    run: &Run,
    delivery: &Delivery,
) -> Result<What, ApiError> {
    let failed = |error: sqlx::Error| internal(&error);
    let (schedule, recipients) = {
        let mut tx = begin(state, tenant).await?;
        match run.schedule_id {
            Some(id) => {
                let schedule = store::any(&mut tx, id).await.map_err(failed)?.ok_or_else(no_report)?;
                (Some(schedule), store::recipients(&mut tx, id).await.map_err(failed)?)
            }
            None => (None, vec![Recipient::User(run.owner_id)]),
        }
    };
    if schedule.as_ref().is_some_and(|schedule| is_off(run, schedule)) {
        return Err(no_report());
    }
    let what = match (&schedule, &run.request) {
        (Some(schedule), _) => schedule.what(),
        (None, Some(request)) => request.0.clone(),
        (None, None) => return Err(no_report()),
    };
    let agreed = schedule.as_ref().and_then(|schedule| schedule.confirmed.as_deref());
    let terms = (run.data(), &what, agreed);
    let asked = rights(state, tenant, view, run.owner(), run.report_id, terms, &recipients).await;
    let rights = asked.map_err(refused)?.map_err(|_| no_report())?;
    let who = delivery.who().ok_or_else(no_report)?;
    if let Who::Address(address) = &who
        && !domains(view).iter().any(|allowed| allowed == domain(address))
    {
        return Err(no_report());
    }
    let named = rights.nameable(recipients);
    let mut tx = begin(state, tenant).await?;
    let most = view.u64_or(MAX_RECIPIENTS, 200);
    let reached = recipients::reached(&mut tx, run.owner(), &named, most)
        .await
        .map_err(failed)?;
    let one = reached.into_iter().find(|one| one.who == who).ok_or_else(no_report)?;
    let known = recipients::known(state, &mut tx, &one, schedule.as_ref(), rights.report, &what.channels).await?;
    match known.reason {
        // What they switched off since is no reason to send a mail without its file.
        None | Some("switchedOff") => Ok(what),
        Some(_) => Err(no_report()),
    }
}

/// Whether the one who gets own figures may still have `part`, and sees what they saw when it was
/// made.
async fn unchanged(
    state: &Records,
    tenant: TenantId,
    view: &View,
    run: &Run,
    delivery: &Delivery,
    (what, mark, part): (&What, &Mark, &str),
) -> Result<(), ApiError> {
    let (Some(user), Some(node)) = (delivery.user_id, delivery.node_id) else {
        return Err(no_report());
    };
    let acting = match acting_at(state, tenant, user, node, delivery.assignment_id).await {
        Ok(acting) => acting,
        Err(Unavailable::Busy(code)) => return Err(ApiError::busy(&code)),
        Err(Unavailable::Gone) => return Err(no_report()),
    };
    let gate = state.gate();
    let assignment = gate.bound(&acting.identity).map(|(_, assignment)| assignment);
    let zone = zone_of(&what.time_zone).map(|zone| (what.time_zone.clone(), zone));
    let saved = Definition::Saved(run.report_id);
    let mut ready = ready(state, acting.identity, user, view, saved, zone, DELIVERIES).await?;
    let caller = &ready.session.caller;
    let may = files::exports(gate, caller)?
        && (!mark.records || part == "chart" || gate.permission_result(caller, EXPORT_RECORDS)?);
    if !may || mark.fingerprint.as_ref() != Some(&fingerprint(&mut ready, assignment).await?) {
        return Err(no_report());
    }
    Ok(())
}

/// What a file is checked against.
#[derive(Clone, Debug)]
pub(super) struct Mark {
    pub(super) fingerprint: Option<Vec<u8>>,
    pub(super) records: bool,
}

// ---- The one-click stop -----------------------------------------------------------------------

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Stop {
    tenant_id: Uuid,
    schedule_id: Uuid,
    user_id: Option<Uuid>,
    address: Option<String>,
}

/// R19: whoever holds the link stops this one schedule, for the one the link names.
async fn stop(
    State(state): State<Records>,
    State(calls): State<InternalCalls>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    if !kn_service::is_internal_caller(&headers, calls.token()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Ok(body) = serde_json::from_slice::<Stop>(&bytes) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Ok(tenant) = TenantId::from_uuid(body.tenant_id) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if body.user_id.is_some() == body.address.is_some() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let stored = async {
        let mut tx = begin(&state, tenant).await?;
        store::stop(&mut tx, body.schedule_id, body.user_id, body.address.as_deref())
            .await
            .map_err(|error| internal(&error))?;
        tx.commit().await.map_err(|error| ApiError::busy(&error.to_string()))
    };
    match stored.await {
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => {
            tracing::warn!(code = error.code(), "a stop of a report schedule could not be kept");
            StatusCode::SERVICE_UNAVAILABLE.into_response()
        }
    }
}
