//! The setup screens' two routes (kn-dev spec p6/17 R27, R37, R38): what a PDF holds, and a form
//! drawn for a sample record. Neither stores anything.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use base64::Engine as _;
use bytes::Bytes;
use core_api::Gate as _;
use core_api::error::ApiError;
use core_documents::forms::hook::{self, SourceProblem, Sources as _};
use core_documents::forms::{self, Form, content, layout};
use core_documents::templates::Model;
use core_metadata::WriteError;
use core_metadata::store::Tx;
use core_settings::api::RequestHead;
use core_wasm::render::{Page, PdfFieldKind, RenderFailure, RenderKind, WidgetBorder};
use kn_service::RequestId;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::{Forms, INSPECTIONS, PREVIEWS, Request, Who, layouts, not_found, render, resolve, start};
use crate::documents::CUSTOMIZE_APPLICATION;
use crate::documents::generate::{self, invalid};

/// The most page images of one answer.
const MAX_IMAGES: usize = 10;

/// `pages` and `dpi`, with their defaults.
fn asked(attributes: &Map<String, Value>) -> Result<(Vec<u32>, u32), ApiError> {
    let pages = match attributes.get("pages") {
        None | Some(Value::Null) => vec![1],
        Some(Value::Array(items)) if (1..=MAX_IMAGES).contains(&items.len()) => {
            let mut pages = Vec::with_capacity(items.len());
            for item in items {
                let page = item
                    .as_u64()
                    .and_then(|page| u32::try_from(page).ok())
                    .filter(|page| *page >= 1 && !pages.contains(page))
                    .ok_or_else(|| invalid("pages", "type", "pages are different page numbers from 1"))?;
                pages.push(page);
            }
            pages
        }
        Some(_) => return Err(invalid("pages", "maxItems", "pages is 1 to 10 page numbers")),
    };
    let dpi = match attributes.get("dpi") {
        None | Some(Value::Null) => 96,
        Some(dpi) => dpi
            .as_u64()
            .filter(|dpi| (48..=200).contains(dpi))
            .and_then(|dpi| u32::try_from(dpi).ok())
            .ok_or_else(|| invalid("dpi", "maximum", "dpi is 48 to 200"))?,
    };
    Ok((pages, dpi))
}

fn images(pages: &[Page]) -> Vec<Value> {
    let image = |png: &[u8]| {
        let png = base64::engine::general_purpose::STANDARD.encode(png);
        format!("data:image/png;base64,{png}")
    };
    pages
        .iter()
        .map(|p| json!({"number": p.number, "width": p.width, "height": p.height, "image": image(&p.png)}))
        .collect()
}

/// A caller with `CUSTOMIZE_APPLICATION`.
async fn admin(request: &Request<'_>, kind: &str) -> Result<Who, ApiError> {
    let mut tx = request.tx(false).await?;
    let who = request.who(&mut tx).await?;
    let gate = request.state.documents.records.gate();
    if gate.permission_result(&who.caller, CUSTOMIZE_APPLICATION)? {
        Ok(who)
    } else {
        Err(ApiError::forbidden("create", kind))
    }
}

fn source_problem(problem: SourceProblem) -> ApiError {
    match problem {
        SourceProblem::Busy => generate::busy(),
        SourceProblem::Unreadable => refused(vec![hook::unreadable()]),
    }
}

fn refused(errors: Vec<core_metadata::FieldError>) -> ApiError {
    ApiError::from(WriteError::Validation(errors))
}

/// `POST /{slug}/api/form-template-inspections`.
pub(crate) async fn inspect(
    State(state): State<Forms>,
    request_id: RequestId,
    head: RequestHead,
    Path(_slug): Path<String>,
    bytes: Bytes,
) -> Response {
    let ctx = core_api::records::context(request_id.clone(), &head, state.documents.records.settings());
    let answer = async {
        let request = Request::open(&state, &head, &request_id).await?;
        admin(&request, INSPECTIONS).await?;
        tokio::time::timeout_at(request.deadline, inspected(&request, &bytes))
            .await
            .map_err(|_| generate::timeout())?
    }
    .await;
    crate::documents::no_store(match answer {
        Ok(body) => ctx.document(StatusCode::CREATED, &body),
        Err(error) => ctx.error(error),
    })
}

async fn inspected(request: &Request<'_>, bytes: &[u8]) -> Result<Value, ApiError> {
    let mut data = super::data(bytes, INSPECTIONS)?;
    let attributes = super::attributes(&mut data, &["source", "pages", "dpi"])?;
    let (pages, dpi) = asked(&attributes)?;
    let limits = forms::Limits::of(&request.view);
    let source = hook::decode(&super::text(&attributes, "source")?, &limits).map_err(|e| refused(vec![*e]))?;
    let tenant = request.scope.id();
    let found = render::inspect(request.state, tenant, &request.view, &request.limits, source.clone())
        .await?
        .map_err(source_problem)?;
    if found.pages.len() as u64 > limits.max_pages {
        return Err(refused(vec![hook::too_large("pages", limits.max_pages)]));
    }
    if pages.iter().any(|page| *page as usize > found.pages.len()) {
        return Err(invalid("pages", "maximum", "the PDF has no such page"));
    }
    let empty = Map::new();
    let output = render::draw(
        request.state,
        render::Draw {
            tenant,
            view: &request.view,
            limits: &request.limits,
            deadline: request.deadline,
            kind: RenderKind::Preview,
            source,
            items: json!({"items": []}).to_string(),
            signature: None,
            item: &empty,
            locale: "en_US".to_owned(),
            now: generate::now_in(&jiff::tz::TimeZone::UTC),
            title: String::new(),
            output: render::images(pages, dpi),
        },
    )
    .await
    .map_err(|(failure, _)| {
        source_problem(match failure {
            RenderFailure::Busy => SourceProblem::Busy,
            _ => SourceProblem::Unreadable,
        })
    })?;
    let sizes: Vec<Value> = found
        .pages
        .iter()
        .enumerate()
        .map(|(index, page)| json!({"number": index + 1, "width": page.width, "height": page.height}))
        .collect();
    let fields: Vec<Value> = found
        .fields
        .iter()
        .map(|field| {
            let boxes: Vec<Value> = field
                .widgets
                .iter()
                // A widget on no page has no box to show.
                .filter_map(|w| w.page.map(|page| (page, w)))
                .map(|(page, w)| {
                    let border = match w.border {
                        WidgetBorder::None => "none",
                        WidgetBorder::Box => "box",
                        WidgetBorder::Comb => "comb",
                    };
                    json!({"page": page, "x": w.x, "y": w.y, "width": w.width, "height": w.height,
                        "border": border, "onValue": w.on_value})
                })
                .collect();
            let kind = match field.kind {
                PdfFieldKind::Text => "text",
                PdfFieldKind::Checkbox => "checkbox",
                PdfFieldKind::Radio => "radio",
                PdfFieldKind::Choice => "choice",
                PdfFieldKind::Signature => "signature",
                PdfFieldKind::Other => "other",
            };
            json!({"name": field.name, "label": field.label, "kind": kind, "maxLength": field.max_length,
                "required": field.required, "readOnly": field.read_only, "multiline": field.multiline,
                "options": field.options, "boxes": boxes})
        })
        .collect();
    Ok(json!({"data": {
        "type": INSPECTIONS,
        // JSON:API needs an id; nothing is stored under it.
        "id": super::wire(INSPECTIONS, Uuid::now_v7()),
        "attributes": {
            "pageCount": found.pages.len(),
            "sizes": sizes,
            "fields": fields,
            "pages": images(&output.pages),
        },
    }}))
}

/// `POST /{slug}/api/form-template-previews`.
pub(crate) async fn preview(
    State(state): State<Forms>,
    request_id: RequestId,
    head: RequestHead,
    Path(_slug): Path<String>,
    bytes: Bytes,
) -> Response {
    let ctx = core_api::records::context(request_id.clone(), &head, state.documents.records.settings());
    let answer = async {
        let request = Request::open(&state, &head, &request_id).await?;
        let who = admin(&request, PREVIEWS).await?;
        // A newer preview by this user cancels this one.
        let running = &state.documents.previews;
        let tenant = request.scope.id().as_uuid();
        let (number, cancelled) = running.start(tenant, who.user);
        let answer = tokio::select! {
            () = cancelled.cancelled() => Err(generate::busy()),
            result = tokio::time::timeout_at(request.deadline, previewed(&request, &who, &bytes)) =>
                result.unwrap_or_else(|_| Err(generate::timeout())),
        };
        running.end(tenant, who.user, number);
        answer
    }
    .await;
    crate::documents::no_store(match answer {
        Ok(body) => ctx.document(StatusCode::CREATED, &body),
        Err(error) => ctx.error(error),
    })
}

/// What a preview draws.
struct Sample {
    /// The template, with a place for every box.
    item: Map<String, Value>,
    model: Model,
    source: Vec<u8>,
    /// Of a saved layout: whether its kept drawing is what would be drawn now (kn-dev spec p6/18
    /// R20).
    current: Option<bool>,
}

/// The body's template: a saved one, or a definition with every problem a save would name, under
/// `definition/…`.
async fn sample(request: &Request<'_>, who: &Who, attributes: &Map<String, Value>) -> Result<Sample, ApiError> {
    let state = request.state;
    let given = |name: &str| attributes.get(name).filter(|value| !value.is_null());
    let mut tx = request.tx(false).await?;
    match (given("template"), given("definition")) {
        (Some(_), None) => {
            let key = super::text(attributes, "template")?;
            let (template, model) = start::template(state, &who.caller, &mut tx, &key, None, false).await?;
            if layout::of(&template.item).is_none() {
                let source = template.item.get("source").and_then(Value::as_str).unwrap_or_default();
                let source = hook::decode(source, &forms::Limits::of(&request.view)).map_err(|e| refused(vec![*e]))?;
                return Ok(Sample {
                    item: template.item,
                    model,
                    source,
                    current: None,
                });
            }
            let drawn = layouts::preview(request, tx, &model, &template.item)
                .await?
                .map_err(refused)?;
            let kept = template.drawing.map(|drawing| drawing.request_sha256);
            Ok(Sample {
                current: Some(kept.as_ref() == Some(&drawn.request_sha256)),
                item: drawn.item,
                model,
                source: drawn.source,
            })
        }
        (None, Some(Value::Object(item))) => {
            let registry = state.documents.records.engine().pipeline().registry();
            let model = Model::load(registry, &mut Tx::Tenant(&mut tx))
                .await
                .map_err(ApiError::from)?;
            let refused_under =
                |errors: Vec<core_metadata::FieldError>| refused(errors.into_iter().map(under).collect());
            if let Some(problem) = layout::one_source(item) {
                return Err(refused_under(vec![problem]));
            }
            if layout::of(item).is_some() {
                let drawn = layouts::preview(request, tx, &model, item)
                    .await?
                    .map_err(refused_under)?;
                return Ok(Sample {
                    item: drawn.item,
                    model,
                    source: drawn.source,
                    current: None,
                });
            }
            drop(tx);
            let limits = forms::Limits::of(&request.view);
            let source = item.get("source").and_then(Value::as_str).unwrap_or_default();
            let source = hook::decode(source, &limits).map_err(|e| refused(vec![under(*e)]))?;
            let sandbox = render::Sandboxed(state.documents.renderers.clone());
            let pages = match sandbox.pages(request.scope.id(), &request.view, &source).await {
                Ok(pages) => pages,
                Err(SourceProblem::Busy) => return Err(generate::busy()),
                Err(SourceProblem::Unreadable) => return Err(refused(vec![under(hook::unreadable())])),
            };
            if pages.len() as u64 > limits.max_pages {
                return Err(refused(vec![under(hook::too_large("pages", limits.max_pages))]));
            }
            let problems = forms::check(&model, item, &limits, Some(&pages));
            if !problems.is_empty() {
                return Err(refused_under(problems));
            }
            Ok(Sample {
                item: item.clone(),
                model,
                source,
                current: None,
            })
        }
        (None, Some(_)) => Err(invalid("definition", "type", "definition is a form template")),
        _ => Err(invalid(
            "template",
            "oneOf",
            "give exactly one of template and definition",
        )),
    }
}

fn under(mut error: core_metadata::FieldError) -> core_metadata::FieldError {
    let field = error.field.take().unwrap_or_default();
    let field = field.trim_start_matches('/');
    error.field = Some(if field.is_empty() {
        "definition".to_owned()
    } else {
        format!("definition/{field}")
    });
    error
}

async fn previewed(request: &Request<'_>, who: &Who, bytes: &[u8]) -> Result<Value, ApiError> {
    let state = request.state;
    let mut data = super::data(bytes, PREVIEWS)?;
    let attributes = super::attributes(&mut data, &["template", "definition", "record", "pages", "dpi"])?;
    let (pages, dpi) = asked(&attributes)?;
    let record = generate::record_text(&super::text(&attributes, "record")?)?;
    let Sample {
        item,
        model,
        source,
        current,
    } = sample(request, who, &attributes).await?;
    let definition = forms::pin(&model, &item).map_err(|_| super::template_unavailable())?;
    let form = Form::of(&definition).map_err(|_| super::template_unavailable())?;
    let mut tx = request.tx(false).await?;
    let record = generate::resolve_record(&state.documents, &mut tx, &form.collection, &record).await?;
    drop(tx);
    let empty = Map::new();
    let reading = resolve::Source::of(request, &definition, &form.collection, record, &empty);
    let resolved = resolve::resolve(reading).await?.ok_or_else(not_found)?;
    let today = jiff::Timestamp::now().to_zoned(resolved.place.zone.clone()).date();
    let output = render::draw(
        state,
        render::Draw {
            tenant: request.scope.id(),
            view: &request.view,
            limits: &request.limits,
            deadline: request.deadline,
            kind: RenderKind::Preview,
            source,
            items: content::preview_items(&form, &resolved.values, &today.to_string()),
            signature: None,
            item: &definition,
            locale: resolved.place.locale.clone(),
            now: generate::now_in(&resolved.place.zone),
            title: form.label.clone(),
            output: render::images(pages, dpi),
        },
    )
    .await
    .map_err(|(failure, limits)| generate::render_error(&failure, &limits))?;
    let mut attributes = json!({
        "pageCount": output.page_count,
        "pages": images(&output.pages),
        "overflow": output.overflow,
    });
    if let Some(current) = current {
        attributes["drawingCurrent"] = json!(current);
    }
    Ok(json!({"data": {
        "type": PREVIEWS,
        "id": super::wire(PREVIEWS, Uuid::now_v7()),
        "attributes": attributes,
    }}))
}
