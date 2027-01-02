//! The save check of `form-templates` on every write path (kn-dev spec p6/17 R2), and the
//! `fields` delete guard.
//!
//! The source is parsed in the sandboxed renderer only (R27), behind [`Sources`]: first its
//! pages, for the boxes, then the blank form drawn whole, because a file can be readable and
//! still fail to draw.

use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use core_metadata::flows::RUN_AS_INACTIVE;
use core_metadata::guards::references::REFERENCE;
use core_metadata::hooks::{HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use core_metadata::store::{self, Record, Tx};
use core_metadata::{FieldError, WriteError};
use core_model::{Collection, SystemCollectionRegistry};
use core_wasm::render::{Output, RenderFailure};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::TenantId;
use kn_settings::{Settings, View};
use serde_json::{Map, Value, json};

use super::{FORM_TEMPLATES, Form, Limits, SOURCE_TOO_LARGE, SOURCE_UNREADABLE, check, content, fields_used, layout};
use crate::assets;
use crate::templates::{self, FieldGuard, Model, error};

/// The validator binding name.
pub const NAME: &str = "form-template";
/// The field delete guard's binding name.
pub const FIELD_GUARD: &str = "form-template-field";

const RUN_AS: &str = "runAs";

/// Why the renderer gave no answer about a source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceProblem {
    /// The file: one answer for every cause (R2).
    Unreadable,
    /// The renderer: not ready, or every slot is taken.
    Busy,
}

/// The sandboxed renderer, as a save uses it.
pub trait Sources: Send + Sync {
    /// Every page's width and height in points, as it is displayed.
    fn pages<'a>(
        &'a self,
        tenant: TenantId,
        view: &'a View,
        source: &'a [u8],
    ) -> BoxFuture<'a, Result<Vec<(f64, f64)>, SourceProblem>>;

    /// The source drawn with `items` (`form-render.v1`): the PDF, checked for active content.
    fn draw<'a>(
        &'a self,
        tenant: TenantId,
        view: &'a View,
        source: &'a [u8],
        items: String,
    ) -> BoxFuture<'a, Result<Vec<u8>, SourceProblem>>;

    /// A layout laid out (kn-dev spec p6/18 R16): its PDF, its answer boxes and what leaves its
    /// place.
    fn lay_out<'a>(
        &'a self,
        tenant: TenantId,
        view: &'a View,
        request: &'a layout::Request,
    ) -> BoxFuture<'a, Result<Output, RenderFailure>>;
}

/// The PDF of a `source` attribute within `limits`.
///
/// # Errors
/// `formSourceUnreadable` or `formSourceTooLarge`, at `source`.
pub fn decode(source: &str, limits: &Limits) -> Result<Vec<u8>, Box<FieldError>> {
    // Base64 holds 3 bytes in 4 characters: too long is refused before it is decoded.
    if source.len() as u64 / 4 * 3 > limits.max_source_bytes + 3 {
        return Err(Box::new(too_large("bytes", limits.max_source_bytes)));
    }
    let bytes = STANDARD.decode(source).map_err(|_| Box::new(unreadable()))?;
    if bytes.len() as u64 > limits.max_source_bytes {
        return Err(Box::new(too_large("bytes", limits.max_source_bytes)));
    }
    Ok(bytes)
}

/// `400 formSourceTooLarge` at `source`.
pub fn too_large(reason: &str, limit: u64) -> FieldError {
    too_large_at("source", reason, limit)
}

/// `400 formSourceTooLarge` at `pointer`.
pub(super) fn too_large_at(pointer: &str, reason: &str, limit: u64) -> FieldError {
    let mut meta = Map::new();
    meta.insert("reason".into(), json!(reason));
    meta.insert("limit".into(), json!(limit));
    error(
        pointer,
        SOURCE_TOO_LARGE,
        format!("The PDF is past the limit of {limit} {reason}"),
    )
    .with_meta(meta)
}

/// `400 formSourceUnreadable` at `source`.
pub fn unreadable() -> FieldError {
    error(
        "source",
        SOURCE_UNREADABLE,
        "The file is not a PDF this service can read and draw",
    )
}

/// The save check.
pub struct Rules {
    settings: Settings,
    sources: Arc<dyn Sources>,
}

impl std::fmt::Debug for Rules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rules").finish_non_exhaustive()
    }
}

/// The attributes that change what the renderer is asked.
const DRAWN: [&str; 3] = ["source", "fields", "signature"];

impl Rules {
    /// Binds the save check and the field delete guard.
    pub fn bind(builder: HooksBuilder, settings: &Settings, sources: Arc<dyn Sources>) -> HooksBuilder {
        builder
            .validator(
                FORM_TEMPLATES,
                NAME,
                Arc::new(Self {
                    settings: settings.clone(),
                    sources,
                }),
            )
            .delete_guard(
                "fields",
                FIELD_GUARD,
                Arc::new(FieldGuard {
                    templates: FORM_TEMPLATES,
                    noun: "form template",
                    used: fields_used,
                }),
            )
    }

    async fn validate_item(
        &self,
        context: HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        before: Option<&Record>,
        after: &Record,
    ) -> Result<Vec<FieldError>, WriteError> {
        let tenant = tx
            .tenant()
            .ok_or_else(|| WriteError::Internal("a form template is written for a tenant".into()))?;
        let view = self
            .settings
            .tenant(tenant)
            .await
            .map_err(|e| WriteError::Internal(e.to_string()))?;
        let limits = Limits::of(&view);
        let model = Model::load(context.pipeline.registry(), tx).await?;
        if layout::one_source(after).is_some() {
            return Ok(check(&model, after, &limits, None));
        }
        if layout::of(after).is_some() {
            return self.validate_layout(context, tx, &model, after, &view).await;
        }
        let drawn = before.is_some_and(|before| DRAWN.iter().all(|name| before.get(*name) == after.get(*name)));
        if drawn {
            // The stored source was read and drawn with these boxes when it was saved.
            return Ok(check(&model, after, &limits, None));
        }
        let source = match decode(after.get("source").and_then(Value::as_str).unwrap_or_default(), &limits) {
            Ok(source) => source,
            Err(problem) => return Ok(with(*problem, check(&model, after, &limits, None))),
        };
        let pages = match self.sources.pages(tenant, &view, &source).await {
            Ok(pages) => pages,
            Err(problem) => return Ok(with(answer(problem)?, check(&model, after, &limits, None))),
        };
        if pages.len() as u64 > limits.max_pages {
            return Ok(with(
                too_large("pages", limits.max_pages),
                check(&model, after, &limits, None),
            ));
        }
        let errors = check(&model, after, &limits, Some(&pages));
        if !errors.is_empty() {
            return Ok(errors);
        }
        let form = Form::of(after).map_err(|e| WriteError::Internal(e.to_string()))?;
        match self
            .sources
            .draw(tenant, &view, &source, content::blank_items(&form))
            .await
        {
            Ok(_) => Ok(Vec::new()),
            Err(problem) => Ok(vec![answer(problem)?]),
        }
    }

    /// A layout's checks that need no drawing (kn-dev spec p6/18 R12 to R15). kn-core's effect hook
    /// draws it, once it is stored.
    async fn validate_layout(
        &self,
        context: HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        model: &Model,
        after: &Record,
        view: &View,
    ) -> Result<Vec<FieldError>, WriteError> {
        let problems = layout_problems(context.registry, tx, model, after, view).await?;
        // A missing asset is the reference guard's `reference` (the schema's `x-kn-ref`), once.
        Ok(problems
            .into_iter()
            .filter(|e| {
                !(e.code() == templates::REFERENCE && e.field.as_deref().is_some_and(|f| f.starts_with("layout/")))
            })
            .collect())
    }
}

/// Every problem of an item with a layout that needs no drawing, for the save and for the preview
/// of a working copy.
///
/// # Errors
/// A read that failed.
pub async fn layout_problems(
    registry: &SystemCollectionRegistry,
    tx: &mut Tx<'_, '_>,
    model: &Model,
    item: &Map<String, Value>,
    view: &View,
) -> Result<Vec<FieldError>, WriteError> {
    let mut errors = check(model, item, &Limits::of(view), None);
    let Ok(form) = Form::of(item) else {
        return Ok(errors);
    };
    if errors.iter().any(|e| e.code() == "schema") {
        return Ok(errors);
    }
    let sizes = assets::sizes(registry, tx, &layout::asset_keys(item)).await?;
    errors.extend(layout::problems(&form, item, &templates::Limits::of(view), &sizes));
    Ok(errors)
}

/// R23: `runAs` names an active user of the tenant. A template that is switched off with its
/// `runAs` unchanged is not checked, so one whose user has left can still be deactivated.
async fn run_as_problem(
    context: HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    before: Option<&Record>,
    after: &Record,
) -> Result<Option<FieldError>, WriteError> {
    let Some(email) = after.get(RUN_AS).and_then(Value::as_str) else {
        return Ok(None);
    };
    let changed = before.is_none_or(|before| before.get(RUN_AS) != after.get(RUN_AS));
    if !changed && after.get("active").and_then(Value::as_bool) != Some(true) {
        return Ok(None);
    }
    let users = context
        .registry
        .get("users")
        .ok_or_else(|| WriteError::Internal("the registry has no users".into()))?;
    let user = store::find_by(tx, users, "email", &json!(email))
        .await?
        .into_iter()
        .next();
    Ok(match user {
        None => Some(error(RUN_AS, REFERENCE, "The run-as user is not a user of the tenant")),
        Some(user) if user.get("status").and_then(Value::as_str) != Some("ACTIVE") => Some(error(
            RUN_AS,
            RUN_AS_INACTIVE,
            "The run-as user is not an active user of the tenant",
        )),
        Some(_) => None,
    })
}

fn with(first: FieldError, mut rest: Vec<FieldError>) -> Vec<FieldError> {
    rest.insert(0, first);
    rest
}

fn answer(problem: SourceProblem) -> Result<FieldError, WriteError> {
    match problem {
        SourceProblem::Unreadable => Ok(unreadable()),
        SourceProblem::Busy => Err(busy()),
    }
}

/// `503 DOCUMENT_RENDER_BUSY`.
pub(super) fn busy() -> WriteError {
    WriteError::Unavailable {
        code: "DOCUMENT_RENDER_BUSY",
        detail: "The document renderer is busy: try again".to_owned(),
        retry_after_secs: 2,
    }
}

impl ValidatorHook for Rules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let mut errors = self.validate_item(context, tx, before, after).await?;
            errors.extend(run_as_problem(context, tx, before, after).await?);
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // The save is checked on its own values against the tenant's definitions, and on the
        // `users` row its `runAs` names.
        [Trigger::AnyCreate, Trigger::AnyUpdate]
            .iter()
            .flat_map(|trigger| StoredRead::each(trigger, "users", &["email", "status"]))
            .collect()
    }
}
