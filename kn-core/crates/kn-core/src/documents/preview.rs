//! `GET /{slug}/api/document-template-options` (kn-dev spec p6/12 C30) and
//! `POST /{slug}/api/document-previews` (→ Preview, C33): the templates a member may generate
//! with, and pages of a saved or unsaved template against a sample record, stored nowhere.

use std::collections::HashMap;
use std::sync::Mutex;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use base64::Engine as _;
use core_api::Gate;
use core_api::error::ApiError;
use core_authz::records::RecordCaller;
use core_documents::templates::{self, Model};
use core_metadata::store::Tx;
use core_settings::api::RequestHead;
use core_wasm::render::{OutputKind, PreviewOptions, RenderCall, RenderKind, RenderShare};
use kn_service::RequestId;
use kn_settings::View;
use serde_json::{Map, Value, json};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::access::{self, Reader};
use super::generate::{self, Built, ReadScopes, Snapshot, Template};
use super::store;
use super::{
    CUSTOMIZE_APPLICATION, DOCUMENT_PREVIEWS, DocumentSettings, Documents, GENERATE_DOCUMENTS, TEMPLATE_OPTIONS,
};

// ---- Template options (C30) ------------------------------------------------------------------

/// `filter[collection]`, required.
fn options_collection(raw: Option<&str>) -> Result<String, ApiError> {
    url::form_urlencoded::parse(raw.unwrap_or_default().as_bytes())
        .find(|(key, _)| key == "filter[collection]")
        .map(|(_, value)| value.into_owned())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ApiError::required_parameter("filter[collection]", "filter[collection] is required"))
}

/// `GET /{slug}/api/document-template-options?filter[collection]=…`: the active templates of
/// that collection whose permission the caller holds, of a collection the caller reads; ordered
/// by `label`, then `key`. A collection the caller cannot read has none.
pub(crate) async fn options(
    State(state): State<Documents>,
    request_id: RequestId,
    head: RequestHead,
    Path(_slug): Path<String>,
) -> Response {
    let ctx = core_api::records::context(request_id, &head, state.records.settings());
    let answer = async {
        let mut opened = super::read::open(&state, &head, false).await?;
        let gate = state.records.gate();
        if !gate.permission_result(&opened.caller, GENERATE_DOCUMENTS)? {
            return Err(ApiError::forbidden("read", TEMPLATE_OPTIONS));
        }
        let collection = options_collection(head.uri.query())?;
        let reader = Reader {
            gate,
            caller: &opened.caller,
            engine: access::engine_of(&state.records, &opened.identity, &opened.caller),
        };
        if ReadScopes::new(&reader)
            .get(&mut opened.tx, &collection)
            .await?
            .is_none()
        {
            return Ok(Vec::new());
        }
        let registry = state.records.engine().pipeline().registry();
        let Some(templates_collection) = registry.get(templates::TEMPLATES) else {
            return Ok(Vec::new());
        };
        let rows = core_metadata::store::find_by(
            &mut Tx::Tenant(&mut opened.tx),
            templates_collection,
            "collection",
            &json!(collection),
        )
        .await
        .map_err(ApiError::from)?;
        let mut options = Vec::new();
        for row in rows {
            if row.get("active").and_then(Value::as_bool) != Some(true) {
                continue;
            }
            if let Some(permission) = row.get("permission").and_then(Value::as_str)
                && !gate.permission_result(&opened.caller, permission)?
            {
                continue;
            }
            let text = |name: &str| row.get(name).and_then(Value::as_str).unwrap_or_default().to_owned();
            options.push((text("label"), text("key"), row.get("description").cloned()));
        }
        options.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
        Ok(options)
    }
    .await;
    super::no_store(match answer {
        Ok(options) => {
            let data: Vec<Value> = options
                .into_iter()
                .map(|(label, key, description)| {
                    json!({
                        "type": TEMPLATE_OPTIONS,
                        "id": key,
                        "attributes": {"key": key, "label": label, "description": description.unwrap_or(Value::Null)},
                    })
                })
                .collect();
            ctx.document(StatusCode::OK, &json!({"data": data}))
        }
        Err(error) => ctx.error(error),
    })
}

// ---- Preview (→ Preview, C33) ----------------------------------------------------------------

/// The previews running in this process, by tenant and user: a newer one cancels the older.
#[derive(Default)]
pub(crate) struct Running(Mutex<HashMap<(Uuid, Uuid), (u64, CancellationToken)>>);

impl Running {
    /// Starts a preview of `user`, cancelling any older one; its number and token.
    pub(crate) fn start(&self, tenant: Uuid, user: Uuid) -> (u64, CancellationToken) {
        let token = CancellationToken::new();
        let mut map = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let number = map.get(&(tenant, user)).map_or(0, |(n, _)| n.wrapping_add(1));
        if let Some((_, older)) = map.insert((tenant, user), (number, token.clone())) {
            older.cancel();
        }
        (number, token)
    }

    /// Forgets preview `number` of `user` when it is still the newest.
    pub(crate) fn end(&self, tenant: Uuid, user: Uuid, number: u64) {
        let mut map = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if map.get(&(tenant, user)).is_some_and(|(n, _)| *n == number) {
            map.remove(&(tenant, user));
        }
    }
}

/// A preview's body (step 1).
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Source {
    /// A saved template's key.
    Saved(String),
    /// An unsaved template item.
    Definition(Map<String, Value>),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Body {
    pub(crate) source: Source,
    pub(crate) record: String,
    pub(crate) pages: Vec<u32>,
    pub(crate) dpi: u32,
}

fn invalid(member: &str, code: &str, detail: &str) -> ApiError {
    ApiError::from(core_metadata::WriteError::Validation(vec![
        core_metadata::FieldError::new(member, code, detail),
    ]))
}

/// Step 1: exactly one of `template` and `definition`; `record`; `pages` (1 to `max_pages`
/// distinct page numbers, default `[1]`); `dpi` 48–200, default 96.
pub(crate) fn body(bytes: &[u8], max_pages: u64) -> Result<Body, ApiError> {
    let document: Value = serde_json::from_slice(bytes).map_err(|_| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "INVALID_PAYLOAD",
            "the body is not a JSON document",
        )
    })?;
    if document.pointer("/data/type").and_then(Value::as_str) != Some(DOCUMENT_PREVIEWS) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "TYPE_MISMATCH",
            "the resource's type is document-previews",
        ));
    }
    let attributes = document
        .pointer("/data/attributes")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("record", "required", "record is required"))?;
    let present = |name: &str| attributes.get(name).is_some_and(|v| !v.is_null());
    let source = match (present("template"), present("definition")) {
        (true, false) => match attributes.get("template") {
            Some(Value::String(key)) if !key.is_empty() => Source::Saved(key.clone()),
            _ => return Err(invalid("template", "type", "template is a template key")),
        },
        (false, true) => match attributes.get("definition") {
            Some(Value::Object(item)) => Source::Definition(item.clone()),
            _ => return Err(invalid("definition", "type", "definition is a template")),
        },
        _ => {
            return Err(invalid(
                "template",
                "oneOf",
                "give exactly one of template and definition",
            ));
        }
    };
    let record = match attributes.get("record") {
        Some(Value::String(record)) => generate::record_text(record)?,
        None | Some(Value::Null) => return Err(invalid("record", "required", "record is required")),
        Some(_) => return Err(invalid("record", "type", "record is a record id")),
    };
    let pages = match attributes.get("pages") {
        None | Some(Value::Null) => vec![1],
        Some(Value::Array(items)) => {
            let mut pages = Vec::with_capacity(items.len());
            for item in items {
                let page = item
                    .as_u64()
                    .filter(|p| *p >= 1)
                    .and_then(|p| u32::try_from(p).ok())
                    .ok_or_else(|| invalid("pages", "type", "pages are page numbers from 1"))?;
                if pages.contains(&page) {
                    return Err(invalid("pages", "uniqueItems", "each page once"));
                }
                pages.push(page);
            }
            if pages.is_empty() || pages.len() as u64 > max_pages {
                return Err(invalid("pages", "maxItems", &format!("1 to {max_pages} pages")));
            }
            pages
        }
        Some(_) => return Err(invalid("pages", "type", "pages are page numbers from 1")),
    };
    let dpi = match attributes.get("dpi") {
        None | Some(Value::Null) => 96,
        Some(value) => value
            .as_u64()
            .filter(|d| (48..=200).contains(d))
            .and_then(|d| u32::try_from(d).ok())
            .ok_or_else(|| invalid("dpi", "maximum", "dpi is 48 to 200"))?,
    };
    Ok(Body {
        source,
        record,
        pages,
        dpi,
    })
}

/// Step 3 for an unsaved definition: the save validator's errors, at pointers under
/// `/data/attributes/definition`.
async fn definition(
    state: &Documents,
    tx: &mut kn_db::TenantTx<'_>,
    view: &View,
    item: Map<String, Value>,
) -> Result<(Template, Model), ApiError> {
    let registry = state.records.engine().pipeline().registry();
    let model = Model::load(registry, &mut Tx::Tenant(tx))
        .await
        .map_err(ApiError::from)?;
    let sizes = core_documents::assets::sizes(registry, &mut Tx::Tenant(tx), &templates::asset_keys(&item))
        .await
        .map_err(ApiError::from)?;
    let problems = templates::check(&model, &item, &templates::Limits::of(view), &sizes);
    if !problems.is_empty() {
        let errors = problems
            .into_iter()
            .map(|mut problem| {
                let field = problem.field.take().unwrap_or_default();
                let field = field.trim_start_matches('/');
                problem.field = Some(if field.is_empty() {
                    "definition".to_owned()
                } else {
                    format!("definition/{field}")
                });
                problem
            })
            .collect();
        return Err(ApiError::from(core_metadata::WriteError::Validation(errors)));
    }
    Ok((Template { item, version: 0 }, model))
}

/// `POST /{slug}/api/document-previews`.
pub(crate) async fn preview(
    State(state): State<Documents>,
    request_id: RequestId,
    head: RequestHead,
    Path(_slug): Path<String>,
    bytes: Bytes,
) -> Response {
    let arrived = Instant::now();
    let ctx = core_api::records::context(request_id.clone(), &head, state.records.settings());
    let answer = run(&state, &head, &request_id, &bytes, arrived).await;
    super::no_store(match answer {
        Ok(body) => ctx.document(StatusCode::CREATED, &body),
        Err(error) => ctx.error(error),
    })
}

async fn run(
    state: &Documents,
    head: &RequestHead,
    request_id: &RequestId,
    bytes: &[u8],
    arrived: Instant,
) -> Result<Value, ApiError> {
    let records = &state.records;
    let gate = records.gate();
    let identity = gate.identify(head).await?;
    if gate.subject(&identity).is_none() {
        return Err(ApiError::no_credential());
    }
    let scope = gate.scope(&identity);
    let (limits, view) = DocumentSettings::of(records.settings(), scope.id()).await;
    let deadline = arrived + limits.deadline;
    // Step 1.
    let body = body(bytes, limits.preview_max_pages)?;
    let mut tx = records
        .db()
        .begin_tenant_read(&scope, kn_db::NodeBinding::root("kn-core:documents/preview"))
        .await
        .map_err(|e| ApiError::internal(&e))?;
    // Step 2.
    let caller = gate.caller(&identity, &mut tx).await?;
    let (user, _) = access::user_of(&caller)?;
    if !gate.permission_result(&caller, CUSTOMIZE_APPLICATION)? {
        return Err(ApiError::forbidden("create", DOCUMENT_PREVIEWS));
    }
    // Step 3.
    let (template, model) = match body.source {
        Source::Saved(key) => generate::template(state, &caller, &mut tx, &view, &key, None, false).await?,
        Source::Definition(item) => definition(state, &mut tx, &view, item).await?,
    };
    let plan = templates::plan::read_plan(&model, &template.item).ok_or_else(generate::unavailable)?;
    let collection = plan.root.clone();
    // Step 4.
    let reader = Reader {
        gate,
        caller: &caller,
        engine: access::engine_of(records, &identity, &caller),
    };
    let record = generate::resolve_record(state, &mut tx, &collection, &body.record).await?;
    generate::check_reads(&reader, &mut tx, &plan, record).await?;
    let registry = state.records.engine().pipeline().registry();
    let light = generate::light(registry, &mut Tx::Tenant(&mut tx), &template.item, &view)
        .await
        .map_err(ApiError::from)?;
    let generator_place = store::user_locale(&mut tx, user)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    drop(tx);
    // A newer preview by this user cancels this one; a gone client drops it.
    let tenant = scope.id().as_uuid();
    let (number, cancelled) = state.previews.start(tenant, user);
    let rendered = tokio::select! {
        () = cancelled.cancelled() => Err(generate::busy()),
        result = tokio::time::timeout_at(
            deadline,
            render(state, head, &identity, request_id, &limits, &view, deadline, &caller, &template, &model, &plan, &collection, record, generator_place, &light, body.pages, body.dpi),
        ) => match result {
            Err(_) => Err(ApiError::new(
                StatusCode::GATEWAY_TIMEOUT,
                super::codes::GENERATION_TIMEOUT,
                "the preview took too long",
            )),
            Ok(result) => result,
        },
    };
    state.previews.end(tenant, user, number);
    rendered
}

#[allow(clippy::too_many_arguments)]
async fn render(
    state: &Documents,
    head: &RequestHead,
    identity: &core_authz::records::Identity,
    request_id: &RequestId,
    limits: &DocumentSettings,
    view: &View,
    deadline: Instant,
    _caller: &RecordCaller,
    template: &Template,
    model: &Model,
    plan: &templates::plan::ReadPlan,
    collection: &str,
    record: Uuid,
    generator_place: (Option<String>, Option<String>),
    light: &Map<String, Value>,
    pages: Vec<u32>,
    dpi: u32,
) -> Result<Value, ApiError> {
    // Step 4's snapshot and step 5's render, as Generate's steps 7 and 8 (no rate).
    let Built {
        request,
        place,
        mut render_limits,
        renderer,
        ..
    } = generate::build(
        state,
        Snapshot {
            slug: &generate::slug_of(head),
            identity,
            request: generate::request_of(request_id),
            limits,
            view,
            deadline,
            item: &template.item,
            model,
            plan,
            collection,
            record,
            generator_place,
            light,
        },
        OutputKind::Preview(PreviewOptions { pages, dpi }),
    )
    .await?;
    let left = deadline.saturating_duration_since(Instant::now());
    render_limits.deadline = render_limits.deadline.min(left);
    let scope = state.records.gate().scope(identity);
    let report = state
        .renderers
        .sandbox()
        .render(
            &renderer,
            RenderCall {
                kind: RenderKind::Preview,
                request,
                limits: render_limits,
                share: RenderShare {
                    tenant: scope.id().as_uuid(),
                    max_concurrent: limits.preview_max_concurrent,
                    slot_wait_ms: limits
                        .slot_wait_ms
                        .min(u64::try_from(left.as_millis()).unwrap_or(u64::MAX)),
                },
            },
        )
        .await;
    let output = report
        .outcome
        .map_err(|failure| generate::render_error(&failure, &render_limits))?;
    if u64::from(output.page_count) > limits.max_pages {
        return Err(super::unprocessable(
            super::codes::TOO_LARGE,
            "the document has too many pages",
            None,
            super::meta(&[("reason", json!("pages")), ("limit", json!(limits.max_pages))]),
        ));
    }
    let images: Vec<Value> = output
        .pages
        .iter()
        .map(|page| {
            json!({
                "number": page.number,
                "width": page.width,
                "height": page.height,
                "image": format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(&page.png)),
            })
        })
        .collect();
    let values: Vec<Value> = output
        .values
        .iter()
        .map(|v| json!({"pointer": v.pointer, "text": v.text}))
        .collect();
    let mut warnings: Vec<Value> = output
        .warnings
        .iter()
        .map(|w| {
            let code = match w.code {
                core_wasm::render::WarningCode::MissingGlyphs => "missingGlyphs",
                core_wasm::render::WarningCode::CellOverflow => "cellOverflow",
            };
            json!({"code": code, "count": w.count})
        })
        .collect();
    if place.fell_back {
        warnings.push(json!({"code": "localeFallback", "count": 1}));
    }
    Ok(json!({
        "data": {
            "type": DOCUMENT_PREVIEWS,
            // JSON:API needs an id on every resource a server answers; nothing is stored under it.
            "id": core_model::prefixes::register_wire(DOCUMENT_PREVIEWS, Uuid::now_v7()),
            "attributes": {
                "pageCount": output.page_count,
                "pages": images,
                "values": values,
                "warnings": warnings,
            },
        },
    }))
}

#[cfg(test)]
mod tests;
