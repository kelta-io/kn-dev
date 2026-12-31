//! `POST /{slug}/api/report-drivers` (kn-dev spec p11/03 R38, R39): what moved one figure of a saved
//! report or of a definition in the request, read as the caller. No model is involved and nothing
//! is stored. **Security path.**

use std::sync::Arc;

use axum::extract::{FromRef, State};
use axum::http::StatusCode;
use axum::response::Response;
use bytes::Bytes;
use core_api::body::Target;
use core_api::error::{ApiError, Context};
use core_api::records::{Gate, context};
use core_query::metrics::{DRIVERS_TOP, MAX_DRIVER_DIMENSIONS};
use core_reporting::drivers::{Asked as Figure, Refusal, compared, drivers, ready as question};
use core_settings::api::RequestHead;
use kn_jsonapi::{Policy, Source};
use kn_service::{RequestId, Routes};
use serde_json::{Map, Value, json};

use super::concurrency::{Limits, Runs};
use super::rules::REPORTS;
use super::{Asked, CELL, CREATE_REPORTS, Definition, Records, answered, bound, broken, created, facts, invalid};
use super::{live_until, malformed, measured, member, no_report, ready, refused, sent};

const PATH: &str = "/{slug}/api/report-drivers";
const DRIVERS: &str = "report-drivers";
/// The most fields a request names.
const MOST_BY: usize = 10;

pub(super) fn add<S>(routes: Routes<S>, runs: Arc<Runs>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    Records: FromRef<S>,
{
    routes.post_api(
        PATH,
        &Policy::NONE,
        move |state: State<Records>, id: RequestId, head: RequestHead, bytes: Bytes| {
            let runs = runs.clone();
            async move { create(state, id, head, bytes, &runs).await }
        },
    )
}

async fn create(
    State(state): State<Records>,
    request_id: RequestId,
    head: RequestHead,
    bytes: Bytes,
    runs: &Runs,
) -> Response {
    let ctx = context(request_id, &head, state.settings());
    answered(&state, &ctx, explain(&state, &ctx, &head, &bytes, runs)).await
}

/// `400` at a member of the request.
fn refusal(refusal: Refusal) -> ApiError {
    let at = |member: &str| Source::Pointer(format!("/data/attributes/{member}"));
    match refusal {
        Refusal::Cell(member) => ApiError::new(StatusCode::BAD_REQUEST, "reportCell", CELL).with_source(at(member)),
        Refusal::Calc(values) => ApiError::new(
            StatusCode::BAD_REQUEST,
            "INVALID_PAYLOAD",
            "This value is calculated from others, so no record moved it.",
        )
        .with_source(at("value"))
        .with_meta(Map::from_iter([(
            "hint".to_owned(),
            json!(format!(
                "Ask about one of the values it is made from: {}.",
                values.join(", ")
            )),
        )])),
        Refusal::NoComparison => malformed(
            "/data/attributes/compare",
            "There is no period to compare with. Name one here, or in the report.",
        ),
        Refusal::By(place) => malformed(
            &format!("/data/attributes/by/{place}"),
            "The figure cannot be split by this field.",
        ),
    }
}

async fn explain(
    state: &Records,
    ctx: &Context,
    head: &RequestHead,
    bytes: &[u8],
    runs: &Runs,
) -> Result<Response, ApiError> {
    let (identity, user, view) = member(state, head).await?;
    let mut sent = sent(
        bytes,
        Target::Create(DRIVERS),
        &[
            "definition",
            "parameters",
            "timeZone",
            "dataset",
            "row",
            "column",
            "value",
            "compare",
            "by",
        ],
        &[("report", REPORTS)],
    )?;
    let saved = sent.named.remove("report");
    let is_saved = saved.is_some();
    let text = |name: &str, value: Option<Value>| match value {
        Some(Value::String(text)) => Ok(text),
        _ => Err(malformed(
            &format!("/data/attributes/{name}"),
            "Name it by its key, as the result has it.",
        )),
    };
    let dataset = text("dataset", sent.attributes.remove("dataset"))?;
    let value = text("value", sent.attributes.remove("value"))?;
    let (row, column) = (sent.attributes.remove("row"), sent.attributes.remove("column"));
    let compare = match sent.attributes.remove("compare") {
        None => None,
        Some(Value::String(text)) if matches!(text.as_str(), "previous" | "previous-year") => Some(text),
        Some(_) => {
            return Err(malformed(
                "/data/attributes/compare",
                "Compare with previous or previous-year.",
            ));
        }
    };
    let by: Option<Vec<String>> = match sent.attributes.remove("by") {
        None => None,
        Some(by) => {
            let paths = by.as_array().filter(|by| !by.is_empty() && by.len() <= MOST_BY);
            let paths = paths.and_then(|by| by.iter().map(|path| path.as_str().map(str::to_owned)).collect());
            Some(paths.ok_or_else(|| malformed("/data/attributes/by", "This is a list of 1 to 10 fields."))?)
        }
    };
    let definition = match (saved, sent.attributes.remove("definition")) {
        (Some(id), None) => Definition::Saved(state.stored_id(REPORTS, &id).ok_or_else(no_report)?),
        (None, Some(definition)) if definition.is_object() => Definition::Given(definition),
        _ => {
            return Err(malformed(
                "/data",
                "Name a saved report or give a definition, not both.",
            ));
        }
    };
    let asked = Asked::read(sent.attributes)?;
    let small = |key: &str| usize::try_from(view.u64_or(key, 5)).unwrap_or(usize::MAX);
    let (fields, top) = (small(MAX_DRIVER_DIMENSIONS), small(DRIVERS_TOP));
    let tenant = state.gate().scope(&identity).id();
    let answer = measured(tenant, async {
        let _place = runs.enter(tenant, user, &Limits::of(&view)).await?;
        let ends = live_until(&view);
        let mut ready = ready(state, identity, user, &view, definition, asked.zone, DRIVERS).await?;
        if by.is_some() && !state.gate().permission_result(&ready.session.caller, CREATE_REPORTS)? {
            return Err(ApiError::forbidden("create", DRIVERS));
        }
        if let Some(compare) = &compare {
            // The same definition with a period to compare with, checked again.
            ready.definition = compared(&ready.definition, &dataset, compare);
            let zone = (ready.facts.clock.time_zone.clone(), ready.facts.clock.zone.clone());
            (ready.checked, ready.facts) =
                facts::check(&mut ready.session.asks(), &view, &ready.definition, zone).await?;
        }
        let Some(sound) = &ready.checked.sound else {
            return Err(if is_saved { broken() } else { invalid(&ready.checked) });
        };
        let figure = Figure {
            dataset: &dataset,
            value: &value,
            row: row.as_ref(),
            column: column.as_ref(),
            by: by.as_deref(),
            fields,
            top,
        };
        let made = loop {
            let (made, needs) = question(&ready.definition, sound, figure, &ready.facts);
            if needs.is_empty() {
                break made.map_err(refusal)?;
            }
            facts::read(&mut ready.session.asks(), &needs, &mut ready.facts).await?;
        };
        bound(&mut ready.session, ends).await?;
        drivers(
            sound,
            &made,
            figure,
            &asked.parameters,
            &ready.facts,
            &mut ready.session,
        )
        .await
        .map_err(refused)
    })
    .await?;
    Ok(created(ctx, DRIVERS, &answer))
}
