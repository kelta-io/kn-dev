//! Source cards (kn-dev spec p11/03 R3, R20, R22): `GET /{slug}/api/report-sources/{collection}`,
//! and the same cards of every collection for a question. The cards are `core_reporting::sources`'s;
//! this reads what they need as the caller. **Security path.**

use axum::extract::{FromRef, Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use core_api::error::{ApiError, Context};
use core_api::records::context;
use core_metadata::collection_schema::{COLLECTION_NOT_FOUND, active_collections};
use core_metadata::store::Tx;
use core_reporting::sources::{Card, Wanted, card};
use core_reporting::start::{listed, starts};
use core_reporting::{Facts, operators};
use core_settings::api::RequestHead;
use jiff::tz::TimeZone;
use kn_jsonapi::Policy;
use kn_service::{RequestId, Routes};
use kn_settings::View;
use serde_json::{Value, json};

use super::{Records, answered, facts, member, own_zone, session};
use crate::metric_definitions::{Asks, Decides};

const PATH: &str = "/{slug}/api/report-sources/{collection}";
const LIST_PATH: &str = "/{slug}/api/report-sources";
const SOURCES: &str = "report-sources";

pub(super) fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    Records: FromRef<S>,
{
    routes
        .get_api(PATH, &Policy::NONE, one)
        .get_api(LIST_PATH, &Policy::NONE, every)
}

/// `GET /{slug}/api/report-sources/{collection}` (R3).
async fn one(
    State(state): State<Records>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, collection)): Path<(String, String)>,
) -> Response {
    let ctx = context(request_id, &head, state.settings());
    answered(&state, &ctx, source(&state, &ctx, &head, &collection)).await
}

async fn source(state: &Records, ctx: &Context, head: &RequestHead, collection: &str) -> Result<Response, ApiError> {
    let (identity, user, view) = member(state, head).await?;
    let mut session = session(state, identity, user, view.clone(), SOURCES).await?;
    let zone = own_zone(&mut session.asks()).await?;
    let mut asks = session.asks();
    let mut known = facts::facts(&asks, &view, zone);
    let metrics = metrics(&mut asks).await?;
    let names = of(&metrics, collection);
    let wanted = Wanted {
        collection,
        metrics: &names,
        depth: known.limits.max_path_depth,
        through: false,
        leave_out_personal: false,
    };
    let card = read(&mut asks, &mut known, wanted).await?.ok_or_else(|| {
        // One text for a name that is unknown, closed or not a source: which one is not said.
        ApiError::new(
            StatusCode::NOT_FOUND,
            COLLECTION_NOT_FOUND,
            "There is no collection with this name that a report can start from.",
        )
    })?;
    let mut attributes = card.attributes;
    begin(&mut asks, &mut known, &mut attributes).await?;
    offer(&mut asks, &mut known, &mut attributes).await?;
    let mut data = json!({"type": SOURCES, "id": collection, "attributes": attributes});
    if card.cut {
        data["meta"] = json!({"more": true});
    }
    Ok(ctx.document(StatusCode::OK, &json!({"data": data})))
}

/// Puts what a new report begins with on the attributes of a card (kn-dev spec p11/04 R2). Here and
/// nowhere else: the cards a question sends stay as [`card`] made them.
async fn begin<R: Decides>(
    asks: &mut Asks<'_, '_, R>,
    known: &mut Facts,
    attributes: &mut Value,
) -> Result<(), ApiError> {
    let (own, metrics) = loop {
        let (own, metrics, needs) = starts(attributes, known);
        if needs.is_empty() {
            break (own, metrics);
        }
        facts::read(asks, &needs, known).await?;
    };
    if let Some(own) = own {
        attributes["start"] = own;
    }
    for (place, start) in metrics.into_iter().enumerate() {
        if let Some(start) = start {
            attributes["metrics"][place]["start"] = start;
        }
    }
    Ok(())
}

/// Puts the comparisons a condition takes on each field of a card (kn-dev spec p8/45 R12). Here and
/// nowhere else, as [`begin`].
async fn offer<R: Decides>(
    asks: &mut Asks<'_, '_, R>,
    known: &mut Facts,
    attributes: &mut Value,
) -> Result<(), ApiError> {
    let served = loop {
        let (served, needs) = operators(attributes, known);
        if needs.is_empty() {
            break served;
        }
        facts::read(asks, &needs, known).await?;
    };
    for (place, operators) in served.into_iter().enumerate() {
        attributes["fields"][place]["operators"] = json!(operators);
    }
    Ok(())
}

/// `GET /{slug}/api/report-sources` (kn-dev spec p11/04 R2): what a report may be about.
async fn every(State(state): State<Records>, request_id: RequestId, head: RequestHead) -> Response {
    let ctx = context(request_id, &head, state.settings());
    answered(&state, &ctx, all(&state, &ctx, &head)).await
}

async fn all(state: &Records, ctx: &Context, head: &RequestHead) -> Result<Response, ApiError> {
    let (identity, user, view) = member(state, head).await?;
    let mut session = session(state, identity, user, view.clone(), SOURCES).await?;
    let zone = own_zone(&mut session.asks()).await?;
    let mut asks = session.asks();
    let mut known = facts::facts(&asks, &view, zone);
    let metrics = metrics(&mut asks).await?;
    let mut data = Vec::new();
    for collection in collections(&mut asks).await? {
        let names = of(&metrics, &collection);
        let found = loop {
            let (found, needs) = listed(&known, &collection, &names);
            if needs.is_empty() {
                break found;
            }
            facts::read(&mut asks, &needs, &mut known).await?;
        };
        data.extend(found.map(|found| json!({"type": SOURCES, "id": collection, "attributes": found})));
    }
    Ok(ctx.document(StatusCode::OK, &json!({"data": data})))
}

/// The names of the workspace's own active collections.
async fn collections<R: Decides>(asks: &mut Asks<'_, '_, R>) -> Result<Vec<String>, ApiError> {
    let registry = asks.engine.pipeline().registry();
    let active = active_collections(&mut Tx::Tenant(&mut *asks.tx), registry).await?;
    let own = |name: &&str| {
        let system = active.index(name).and_then(|own| own.get("systemCollection").cloned());
        system != Some(Value::Bool(true))
    };
    Ok(active.names().filter(own).map(str::to_owned).collect())
}

/// The active metrics by the collection each measures.
async fn metrics<R: Decides>(asks: &mut Asks<'_, '_, R>) -> Result<Vec<(String, String)>, ApiError> {
    let all = asks.metrics(None).await?.into_iter().filter(|metric| metric.active);
    Ok(all.map(|metric| (metric.collection, metric.name)).collect())
}

fn of(metrics: &[(String, String)], collection: &str) -> Vec<String> {
    let own = metrics.iter().filter(|(on, _)| on == collection);
    own.map(|(_, name)| name.clone()).collect()
}

/// One card, once all it needs was read.
async fn read<R: Decides>(
    asks: &mut Asks<'_, '_, R>,
    known: &mut Facts,
    wanted: Wanted<'_>,
) -> Result<Option<Card>, ApiError> {
    let made = loop {
        let (made, needs) = card(known, wanted);
        if needs.is_empty() {
            break made;
        }
        facts::read(asks, &needs, known).await?;
    };
    let Some(mut card) = made else { return Ok(None) };
    let asked: Vec<_> = card.options.iter().map(|(_, labels)| labels.clone()).collect();
    card.label(facts::labels(asks, &asked).await?);
    Ok(Some(card))
}

/// Whether the caller can start a report from `collection`.
pub(super) async fn is_source<R: Decides>(
    asks: &mut Asks<'_, '_, R>,
    view: &View,
    zone: (String, TimeZone),
    collection: &str,
) -> Result<bool, ApiError> {
    let mut known = facts::facts(asks, view, zone);
    let wanted = Wanted {
        collection,
        metrics: &[],
        depth: 1,
        through: false,
        leave_out_personal: false,
    };
    Ok(read(asks, &mut known, wanted).await?.is_some())
}

/// The cards of every collection the caller can start a report from, as a question sends them, and
/// the facts they rest on.
pub(super) async fn catalog<R: Decides>(
    asks: &mut Asks<'_, '_, R>,
    view: &View,
    zone: (String, TimeZone),
    leave_out_personal: bool,
) -> Result<(Vec<Card>, Facts), ApiError> {
    let mut known = facts::facts(asks, view, zone);
    let metrics = metrics(asks).await?;
    let collections = collections(asks).await?;
    let mut cards = Vec::with_capacity(collections.len());
    for collection in &collections {
        let names = of(&metrics, collection);
        let wanted = Wanted {
            collection,
            metrics: &names,
            depth: 1,
            through: true,
            leave_out_personal,
        };
        cards.extend(read(asks, &mut known, wanted).await?);
    }
    Ok((cards, known))
}
