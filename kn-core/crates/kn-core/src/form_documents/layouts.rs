//! Forms designed as a layout (kn-dev spec p6/18, part B): the drawing a save keeps (R16, R17), the
//! copy the first start of a version takes (R17, R27), and what the preview draws anew (R25).
//!
//! Nothing after a form's start reads a layout: the revision holds a source and places, as an
//! uploaded form's does (R18; scan `form_paths_do_not_read_layout`).

use std::sync::Arc;

use core_api::error::ApiError;
use core_documents::forms::hook::{self, Sources};
use core_documents::forms::layout::{self, DRAWN, Request};
use core_documents::forms::{self, FORM_TEMPLATES};
use core_documents::templates::Model;
use core_metadata::WriteError;
use core_metadata::hooks::{EffectHook, HookContext, HooksBuilder};
use core_metadata::store::{Record, Tx};
use core_model::SystemCollectionRegistry;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_outbox::PendingReceipt;
use kn_settings::{Settings, View};
use serde_json::{Map, Value};
use uuid::Uuid;

use super::start::Template;
use super::{render, store, template_unavailable};
use crate::documents::generate;

/// The effect binding's name.
const DRAW: &str = "form-template-drawing";

/// Draws a layout when its template is written, in the write's transaction: what it refuses rolls
/// the write back.
struct Draws {
    settings: Settings,
    sources: Arc<dyn Sources>,
}

/// Binds the save's drawing.
pub(crate) fn bind(builder: HooksBuilder, settings: &Settings, sources: Arc<dyn Sources>) -> HooksBuilder {
    builder.effect(
        FORM_TEMPLATES,
        DRAW,
        Arc::new(Draws {
            settings: settings.clone(),
            sources,
        }),
    )
}

impl EffectHook for Draws {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            self.draw(context.registry, tx, previous, stored).await?;
            Ok(Vec::new())
        }
        .boxed()
    }
}

impl Draws {
    async fn draw(
        &self,
        registry: &SystemCollectionRegistry,
        tx: &mut Tx<'_, '_>,
        previous: Option<&Record>,
        stored: &Record,
    ) -> Result<(), WriteError> {
        let had = previous.is_some_and(|previous| layout::of(previous).is_some());
        let has = layout::of(stored).is_some();
        // Only a change of what is drawn draws: nothing else may be refused by the renderer (R17).
        let same = previous.is_some_and(|previous| DRAWN.iter().all(|name| previous.get(*name) == stored.get(*name)));
        if !has && !had || has && same {
            return Ok(());
        }
        let id = stored
            .get("id")
            .and_then(Value::as_str)
            .and_then(|id| Uuid::try_parse(id).ok())
            .ok_or_else(|| WriteError::Internal("a form template without its id".into()))?;
        let Tx::Tenant(tenant) = &mut *tx else {
            return Err(WriteError::Internal(
                "a form's layout is written in its tenant's transaction".into(),
            ));
        };
        if !has {
            return store::delete_drawing(tenant, id).await.map_err(WriteError::Database);
        }
        let scope = tenant.tenant();
        let view = self
            .settings
            .tenant(scope)
            .await
            .map_err(|e| WriteError::Internal(e.to_string()))?;
        let request = request(registry, tx, stored, &view).await?;
        let drawing = layout::draw(&*self.sources, scope, &view, stored, &request)
            .await?
            .map_err(WriteError::Validation)?;
        let Tx::Tenant(tenant) = tx else {
            return Ok(());
        };
        store::put_drawing(tenant, id, &drawing)
            .await
            .map_err(WriteError::Database)
    }
}

/// What the renderer is asked for `item`'s layout, with its images and its theme's colours as they
/// are now.
async fn request(
    registry: &SystemCollectionRegistry,
    tx: &mut Tx<'_, '_>,
    item: &Map<String, Value>,
    view: &View,
) -> Result<Request, WriteError> {
    let empty = Map::new();
    let design = layout::of(item).unwrap_or(&empty);
    let light = generate::light(registry, tx, design, view).await?;
    let assets = generate::assets(registry, tx, design).await?;
    Ok(Request::of(item, &light, assets))
}

/// `item` as a form starts with it, and its source PDF: an uploaded one's own, or its kept drawing's
/// with every place in the item (R17, R27).
pub(crate) fn started(template: &Template, view: &View) -> Result<(Map<String, Value>, Source), ApiError> {
    if layout::of(&template.item).is_none() {
        let source = template.item.get("source").and_then(Value::as_str).unwrap_or_default();
        // The save checked it; a limit lowered since makes the template unusable, not the start wrong.
        let bytes = hook::decode(source, &forms::Limits::of(view)).map_err(|_| template_unavailable())?;
        return Ok((template.item.clone(), Source { bytes, pages: None }));
    }
    let fault = |reason: &str| {
        tracing::error!(template = %template.id, version = template.version, reason, "a form's layout has no usable drawing");
        template_unavailable()
    };
    let drawing = template.drawing.as_ref().ok_or_else(|| fault("it is missing"))?;
    let item = layout::with_places(&template.item, drawing).map_err(|problem| fault(&problem))?;
    let source = Source {
        bytes: drawing.source.clone(),
        pages: Some(drawing.pages.clone()),
    };
    Ok((item, source))
}

/// The PDF a form is drawn on.
pub(crate) struct Source {
    pub(crate) bytes: Vec<u8>,
    /// Each page's size, when a save kept it: no start opens its own drawing again.
    pub(crate) pages: Option<Vec<(f64, f64)>>,
}

/// A layout drawn for a preview; nothing is stored.
pub(crate) struct Previewed {
    /// The item, with the places its save would give it.
    pub(crate) item: Map<String, Value>,
    pub(crate) source: Vec<u8>,
    /// [`Request::digest`].
    pub(crate) request_sha256: String,
}

/// Lays `item` out as its save would (R25), once `tx` has given everything it reads.
pub(crate) async fn preview(
    request: &super::Request<'_>,
    mut tx: kn_db::TenantTx<'_>,
    model: &Model,
    item: &Map<String, Value>,
) -> Result<Result<Previewed, Vec<core_metadata::FieldError>>, ApiError> {
    let records = &request.state.documents.records;
    let registry = records.engine().pipeline().registry();
    let view = &request.view;
    let mut held = Tx::Tenant(&mut tx);
    let problems = hook::layout_problems(registry, &mut held, model, item, view)
        .await
        .map_err(ApiError::from)?;
    if !problems.is_empty() {
        return Ok(Err(problems));
    }
    let asked = self::request(registry, &mut held, item, view)
        .await
        .map_err(ApiError::from)?;
    drop(tx);
    let sandbox = render::Sandboxed(request.state.documents.renderers.clone());
    let drawn = layout::draw(&sandbox, request.scope.id(), view, item, &asked)
        .await
        .map_err(ApiError::from)?;
    Ok(match drawn {
        Ok(drawing) => Ok(Previewed {
            item: layout::with_places(item, &drawing).map_err(|problem| ApiError::internal(&problem))?,
            source: drawing.source,
            request_sha256: drawing.request_sha256,
        }),
        Err(problems) => Err(problems),
    })
}
