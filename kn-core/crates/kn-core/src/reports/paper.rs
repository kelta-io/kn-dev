//! `POST /{slug}/api/report-paper-previews` (kn-dev spec p11/05 R28): pages of a report as they would
//! be printed, for the one who builds it. **Security path.** Nothing is stored; a newer preview of the
//! same person stops the older. What a file of theirs would leave out, a preview leaves out too.

use std::sync::Arc;

use axum::extract::{FromRef, State};
use axum::http::StatusCode;
use axum::response::Response;
use base64::Engine as _;
use bytes::Bytes;
use core_api::Gate as _;
use core_api::error::{ApiError, Context};
use core_api::records::context;
use core_settings::api::RequestHead;
use core_wasm::render::RenderKind;
use kn_jsonapi::{Policy, Source};
use kn_service::{RequestId, Routes};
use kn_settings::View;
use serde_json::{Value, json};
use uuid::Uuid;

use super::concurrency::{Limits, Runs};
use super::contents::{self, Format, Most, Named, Problem, Stopped};
use super::filing::{Drawing, draw};
use super::ready;
use super::{Asked, Definition, ai, answered, attributes, created, invalid, live_until, malformed, measured, member};
use crate::documents::Documents;
use crate::documents::generate::busy;
use crate::form_documents::render::images;

const PATH: &str = "/{slug}/api/report-paper-previews";
const PREVIEWS: &str = "report-paper-previews";
/// The most pages of one answer.
const PAGES: usize = 3;
/// Sharp at the builder's width and twice its pixels.
const DPI: u32 = 110;
const TITLE: usize = 200;

pub(super) fn add<S>(routes: Routes<S>, runs: Arc<Runs>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    Documents: FromRef<S>,
{
    routes.post_api(
        PATH,
        &Policy::NONE,
        move |State(state): State<Documents>, id: RequestId, head: RequestHead, bytes: Bytes| {
            let runs = runs.clone();
            async move {
                let ctx = context(id, &head, state.records.settings());
                let work = preview(&state, &ctx, &head, &bytes, &runs);
                answered(&state.records, &ctx, work).await
            }
        },
    )
}

/// The page numbers asked for, each once and in order.
fn pages(given: Option<Value>) -> Result<Vec<u32>, ApiError> {
    let wrong = || {
        malformed(
            "/data/attributes/pages",
            "These are one to three page numbers, each once.",
        )
    };
    let Some(given) = given else { return Ok(vec![1]) };
    let numbers: Option<Vec<u32>> = given.as_array().and_then(|pages| {
        let number = |page: &Value| {
            page.as_u64()
                .filter(|page| *page > 0)
                .and_then(|page| page.try_into().ok())
        };
        pages.iter().map(number).collect()
    });
    let mut numbers = numbers.ok_or_else(wrong)?;
    let asked = numbers.len();
    numbers.sort_unstable();
    numbers.dedup();
    if asked == 0 || asked > PAGES || numbers.len() != asked {
        return Err(wrong());
    }
    Ok(numbers)
}

async fn preview(
    state: &Documents,
    ctx: &Context,
    head: &RequestHead,
    bytes: &[u8],
    runs: &Runs,
) -> Result<Response, ApiError> {
    let records = &state.records;
    let (identity, user, view) = member(records, head).await?;
    ai::in_person(&identity)?;
    let (definition, mut given) = attributes(bytes, PREVIEWS, &["title", "parameters", "timeZone", "pages"])?;
    let title = match given.remove("title") {
        None => String::new(),
        Some(Value::String(title)) if title.chars().count() <= TITLE => title,
        Some(_) => return Err(malformed("/data/attributes/title", "A title is a short text.")),
    };
    let pages = pages(given.remove("pages"))?;
    let asked = Asked::read(given)?;
    let tenant = records.gate().scope(&identity).id();
    let (number, cancelled) = state.report_previews.start(tenant.as_uuid(), user);
    let done = Ended {
        state,
        tenant: tenant.as_uuid(),
        user,
        number,
    };
    let work = async {
        let contents = measured(tenant, async {
            let _place = runs.enter(tenant, user, &Limits::of(&view)).await?;
            let zone = asked.zone.clone();
            let ready = ready(
                records,
                identity,
                user,
                &view,
                Definition::Given(definition),
                zone,
                PREVIEWS,
            )
            .await?;
            if !ready.checked.valid() {
                return Err(invalid(&ready.checked));
            }
            let choice = contents::choose(&ready, Format::Pdf, None)?;
            let named = Named { title, address: None };
            let ends = live_until(&view);
            let read = contents::read(ready, named, &choice, &asked.parameters, Format::Pdf, ends, None).await;
            Ok((
                read.map(|read| read.contents)
                    .map_err(|stopped| refused(stopped, &view))?,
                false,
            ))
        })
        .await?;
        let now = contents.now();
        let page = Arc::new(contents)
            .made(Format::Pdf, None)
            .await
            .map_err(|stopped| refused(stopped, &view))?;
        let drawing = Drawing {
            tenant,
            view: &view,
            kind: RenderKind::Preview,
            page,
            now,
            output: images(pages, DPI),
            ends: live_until(&view),
        };
        draw(state, drawing).await.map_err(|stopped| refused(stopped, &view))
    };
    let drawn = tokio::select! {
        () = cancelled.cancelled() => Err(busy()),
        drawn = work => drawn,
    };
    drop(done);
    let drawn = drawn?;
    let image = |png: &[u8]| {
        let text = base64::engine::general_purpose::STANDARD.encode(png);
        format!("data:image/png;base64,{text}")
    };
    let pages: Vec<Value> = drawn
        .pages
        .iter()
        .map(|page| json!({"number": page.number, "width": page.width, "height": page.height, "image": image(&page.png)}))
        .collect();
    let answer = json!({"pageCount": drawn.page_count, "maxPages": Most::of(&view).pages, "pages": pages});
    Ok(created(ctx, PREVIEWS, &answer))
}

/// Forgets a preview that ended, or whose request went away.
struct Ended<'a> {
    state: &'a Documents,
    tenant: Uuid,
    user: Uuid,
    number: u64,
}

impl Drop for Ended<'_> {
    fn drop(&mut self) {
        self.state.report_previews.end(self.tenant, self.user, self.number);
    }
}

/// Why there are no pages, as the builder says it.
fn refused(stopped: Stopped, view: &View) -> ApiError {
    let problem = match stopped {
        Stopped::Error(error) => return error,
        Stopped::Problem(problem) => problem,
    };
    let detail = match problem {
        Problem::TooLarge { .. } => "This report is too large for a PDF. Show less of it, or take it as Excel.",
        Problem::TimedOut => return ApiError::from(core_query::EngineError::Timeout),
        _ => {
            tracing::debug!(max = Most::of(view).pages, "a preview of a report's pages failed");
            return ApiError::internal(&"the pages of a report could not be drawn");
        }
    };
    let meta = problem.json().as_object().cloned().unwrap_or_default();
    let meta = meta.into_iter().filter(|(name, _)| name != "code").collect();
    ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, problem.code(), detail)
        .with_source(Source::Pointer("/data/attributes/definition".to_owned()))
        .with_meta(meta)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_to_three_pages_each_once() {
        assert_eq!(pages(None).unwrap(), [1]);
        assert_eq!(pages(Some(json!([3, 1]))).unwrap(), [1, 3]);
        for wrong in [
            json!([]),
            json!([0]),
            json!([1, 1]),
            json!([1, 2, 3, 4]),
            json!("1"),
            json!([1.5]),
        ] {
            assert!(pages(Some(wrong.clone())).is_err(), "{wrong}");
        }
    }
}
