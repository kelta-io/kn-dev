//! `POST /{slug}/api/report-drills` (kn-dev spec p11/02 R30, R31): the records behind one figure of a
//! saved report or of a definition in the request, read as the caller. **Security path.** Nothing is
//! stored.

use std::sync::Arc;

use axum::extract::{FromRef, State};
use axum::response::Response;
use bytes::Bytes;
use core_api::body::Target;
use core_api::error::{ApiError, Context};
use core_api::records::{Gate, context};
use core_settings::api::RequestHead;
use kn_jsonapi::Policy;
use kn_service::{RequestId, Routes};
use serde_json::{Value, json};

use super::concurrency::{Limits, Runs};
use super::rules::REPORTS;
use super::{Asked, Definition, Records, answered, bound, broken, created, invalid, live_until, malformed, measured};
use super::{member, no_report, ready, refused, sent};

/// The drill.
pub(super) const PATH: &str = "/{slug}/api/report-drills";
const DRILLS: &str = "report-drills";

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
    answered(&state, &ctx, drill(&state, &ctx, &head, &bytes, runs)).await
}

async fn drill(
    state: &Records,
    ctx: &Context,
    head: &RequestHead,
    bytes: &[u8],
    runs: &Runs,
) -> Result<Response, ApiError> {
    let (identity, user, view) = member(state, head).await?;
    let mut sent = sent(
        bytes,
        Target::Create(DRILLS),
        &[
            "definition",
            "parameters",
            "timeZone",
            "dataset",
            "row",
            "column",
            "value",
        ],
        &[("report", REPORTS)],
    )?;
    let saved = sent.named.remove("report");
    let is_saved = saved.is_some();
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
    let text = |name: &str, value: Option<Value>| match value {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(_) => Err(malformed(&format!("/data/attributes/{name}"), "This is a key.")),
    };
    let dataset = text("dataset", sent.attributes.remove("dataset"))?
        .ok_or_else(|| malformed("/data/attributes/dataset", "Name the dataset of the figure."))?;
    let row = sent
        .attributes
        .remove("row")
        .filter(Value::is_object)
        .ok_or_else(|| malformed("/data/attributes/row", "Name the row, as the result has it."))?;
    let column = sent.attributes.remove("column");
    let value = text("value", sent.attributes.remove("value"))?;
    let asked = Asked::read(sent.attributes)?;
    let tenant = state.gate().scope(&identity).id();
    let answer = measured(tenant, async {
        let _place = runs.enter(tenant, user, &Limits::of(&view)).await?;
        let ends = live_until(&view);
        let mut ready = ready(state, identity, user, &view, definition, asked.zone, DRILLS).await?;
        let Some(sound) = &ready.checked.sound else {
            // What is wrong is said only to someone who sent it.
            return Err(if is_saved { broken() } else { invalid(&ready.checked) });
        };
        bound(&mut ready.session, ends).await?;
        let cell = core_reporting::drill::Asked {
            dataset: &dataset,
            row: &row,
            column: column.as_ref(),
            value: value.as_deref(),
        };
        let found = core_reporting::drill::drill(sound, &asked.parameters, cell, &ready.facts, &mut ready.session)
            .await
            .map_err(refused)?;
        let answer = json!({
            "ranAt": ready.facts.clock.now.to_string(),
            "timeZone": ready.facts.clock.time_zone,
            "dataset": dataset,
            "figure": found.figure,
            "records": found.records,
            "list": found.list,
        });
        Ok((answer, found.timed_out))
    })
    .await?;
    Ok(created(ctx, DRILLS, &answer))
}
