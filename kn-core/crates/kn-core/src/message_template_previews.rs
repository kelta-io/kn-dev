//! `POST /{slug}/api/message-template-previews` (kn-dev spec p8/45 R36): what an unsaved message
//! template looks like when it is sent. **Security path.** It is a creation resource that is not
//! stored (`201`, no `Location`, `Cache-Control: no-store`), and it sends nothing.
//!
//! It makes the save's checks and renders with the function kn-notify renders a send with
//! ([`core_metadata::message_templates::render`]), with the workspace's brand read in the caller's
//! own transaction and a send's limits. A variable the caller gives no value for takes a sample. No
//! value and no source is in a log, a span, a metric or an error.

use axum::body::Bytes;
use axum::extract::{FromRef, State};
use axum::http::StatusCode;
use axum::response::Response;
use core_api::RecordsState;
use core_api::body::{self, Target};
use core_api::error::{ApiError, Context};
use core_api::records::{Gate, context};
use core_authz::RecordGate;
use core_authz::internal::template_variants;
use core_metadata::message_templates::render::{self, Brand};
use core_metadata::message_templates::{self, samples};
use core_metadata::{FieldError, WriteError};
use core_settings::api::RequestHead;
use kn_config::Secret;
use kn_jsonapi::{ErrorObject, Source};
use kn_service::{RequestId, Routes};
use kn_settings::View;
use kn_template::Limits;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::documents::{CUSTOMIZE_APPLICATION, no_store};

/// The route.
pub const PATH: &str = "/{slug}/api/message-template-previews";
const TYPE: &str = "message-template-previews";
/// kn-notify's limits of a send, and their seeded defaults for a platform without it.
const FUEL: (&str, u64) = ("notify.render.fuel", 100_000);
const MESSAGE_BYTES: (&str, u64) = ("notify.message.max-bytes", 1_048_576);
const UI_BASE_URL: &str = "platform.ui-base-url";
const PUBLIC_BASE_URL: &str = "platform.public-base-url";

type Records = RecordsState<RecordGate>;

/// Adds the route.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    Records: FromRef<S>,
{
    routes.post_api(PATH, &core_api::routes::NONE, create)
}

async fn create(State(state): State<Records>, request_id: RequestId, head: RequestHead, bytes: Bytes) -> Response {
    let ctx = context(request_id, &head, state.settings());
    no_store(match serve(&state, &ctx, &head, &bytes).await {
        Ok(response) => response,
        Err(error) => ctx.error(error),
    })
}

async fn serve(state: &Records, ctx: &Context, head: &RequestHead, bytes: &[u8]) -> Result<Response, ApiError> {
    let gate = state.gate();
    let identity = gate.identify(head).await?;
    if gate.is_guest(&identity) || gate.subject(&identity).is_none() {
        return Err(ApiError::no_credential());
    }
    let scope = gate.scope(&identity);
    let mut tx = state
        .db()
        .begin_tenant_read(&scope, gate.binding(&identity))
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let caller = gate.caller(&identity, &mut tx).await?;
    if !gate.permission_result(&caller, CUSTOMIZE_APPLICATION)? {
        return Err(ApiError::forbidden("create", TYPE));
    }
    let asked = Asked::read(bytes)?;
    let registry = state.engine().pipeline().registry();
    let parts = message_templates::draft(registry, &asked.template).map_err(|found| refused("template/", found))?;
    let variables = asked.template.get("variables").unwrap_or(&Value::Null);
    let wrong = samples::errors(variables, &asked.values, message_templates::backtrack_limit(registry));
    if !wrong.is_empty() {
        return Err(refused("", wrong));
    }
    let values = Value::Object(samples::values(variables, &asked.values));
    let branding = template_variants::at(state.settings(), &mut tx, None)
        .await
        .map_err(|_| ApiError::busy("the brand of a mail cannot be read"))?;
    tx.rollback().await.map_err(|e| ApiError::internal(&e))?;
    let brand = template_variants::brand(
        branding.theme.as_ref(),
        &branding.origins,
        branding.brand_name.as_deref(),
    );
    let of = |member: &str| brand.get(member).and_then(Value::as_str);
    let view = state
        .settings()
        .tenant(scope.id())
        .await
        .map_err(|e| ApiError::busy(&e.to_string()))?;
    let base = |key: &str| view.get_or(key, String::new());
    let tenant = identity.tenant();
    let mail = render::render(
        render::Sources {
            subject: &parts.subject,
            html: &parts.html,
            text: parts.text.as_deref(),
        },
        render::Context {
            tenant_name: &tenant.name,
            tenant_slug: &tenant.slug,
            tenant_brand: &Brand::checked(of("logoUrl"), of("primaryColor")).named(of("name")),
            tenant_app_url: &render::app_url(Some(&base(UI_BASE_URL)), Some(&base(PUBLIC_BASE_URL)), &tenant.slug),
            recipient: &Secret::new(samples::RECIPIENT.to_owned()),
            variables: &values,
        },
        limits(&view),
    )
    .map_err(|error| not_rendered(&error))?;
    // What the blocks were turned into, for an author who goes on in HTML (R39).
    let designed = asked
        .template
        .get(message_templates::BODY)
        .is_some_and(|body| !body.is_null());
    let source = designed.then(|| json!({"html": parts.html, "text": parts.text}));
    let body = json!({"data": {
        "type": TYPE,
        "id": core_model::prefixes::register_wire(TYPE, Uuid::now_v7()),
        "attributes": {
            "subject": mail.subject.expose(),
            "html": mail.html.expose(),
            "text": mail.text.as_ref().map(Secret::expose),
            "values": values,
            "source": source,
        },
    }});
    Ok(ctx.document(StatusCode::CREATED, &body))
}

fn limits(view: &View) -> Limits {
    let of = |(key, default): (&str, u64)| view.u64_or(key, default);
    Limits {
        fuel: of(FUEL),
        max_bytes: usize::try_from(of(MESSAGE_BYTES)).unwrap_or(usize::MAX),
    }
}

/// The save's errors, at pointers under `under`.
fn refused(under: &str, mut errors: Vec<FieldError>) -> ApiError {
    for error in &mut errors {
        error.field = Some(format!("{under}{}", error.field.as_deref().unwrap_or_default()));
    }
    WriteError::Validation(errors).into()
}

/// `422`: a part that does not render with these values; the reason is a category, never a value.
fn not_rendered(error: &render::Error) -> ApiError {
    let part = error.part();
    let why = match error {
        render::Error::Part { reason, .. } => reason.to_string(),
        other => other.to_string(),
    };
    ApiError::of(
        ErrorObject::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "TEMPLATE_RENDER_FAILED",
            format!("The {part} could not be rendered: {why}"),
        )
        .with_source(Source::Pointer(format!("/data/attributes/template/{part}")))
        .with_meta("part", json!(part)),
    )
}

/// What is asked.
struct Asked {
    template: Map<String, Value>,
    values: Map<String, Value>,
}

fn malformed(pointer: &str, detail: &str) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail).with_source(Source::Pointer(pointer.to_owned()))
}

/// The first member of `object` that is none of `known`, refused under `parent`.
fn closed(object: &Map<String, Value>, known: &[&str], parent: &str) -> Result<(), ApiError> {
    match object.keys().find(|name| !known.contains(&name.as_str())) {
        Some(name) => Err(malformed(
            &format!("{parent}/{}", core_catalogs::document_schema::escape(name)),
            "This member is not part of the resource.",
        )),
        None => Ok(()),
    }
}

impl Asked {
    fn read(bytes: &[u8]) -> Result<Self, ApiError> {
        let mut data = body::resource_object(bytes, Target::Create(TYPE))?;
        closed(&data, &["type", "attributes"], "/data")?;
        let Some(Value::Object(mut attributes)) = data.remove("attributes") else {
            return Err(malformed("/data/attributes", "The resource needs attributes."));
        };
        closed(&attributes, &["template", "values"], "/data/attributes")?;
        let Some(Value::Object(template)) = attributes.remove("template") else {
            return Err(malformed(
                "/data/attributes/template",
                "template is the message template to preview.",
            ));
        };
        closed(&template, &message_templates::DRAFT, "/data/attributes/template")?;
        let values = match attributes.remove("values") {
            None => Map::new(),
            Some(Value::Object(values)) => values,
            Some(_) => {
                return Err(malformed(
                    "/data/attributes/values",
                    "values is an object of values by variable name.",
                ));
            }
        };
        Ok(Self { template, values })
    }
}
