//! Public JSON:API send/log and the constant-time-authenticated internal send and credential
//! test port.
use crate::{
    admission, core_client, credential_test, email_log, locale, metrics, retention,
    settings::{NotifySettings, Values},
    store, template, tls, tools,
};
use axum::{
    body::{Bytes, to_bytes},
    extract::{Path, Request, State},
    http::{HeaderValue, StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
};
use core_api::{ApiError, Context};
use kn_config::{Live, Secret};
use kn_db::{Db, TenantId};
use kn_jsonapi::{LinkBuilder, Policy, QueryParams, Source};
use kn_nats::EventContext;
use kn_outbox::Outbox;
use kn_service::{RequestId, Routes, assertion::Verifier};
use serde_json::{Value, json};
use std::sync::Arc;
use uuid::Uuid;
/// Public API assertion audience.
pub const AUDIENCE: &str = "kn-notify";
/// Email log query families; no compound documents or implementation parameters.
pub const LIST: Policy = Policy::new().fields().sort().page().filter();
/// A singleton accepts exactly its sparse fieldset.
pub const GET: Policy = Policy::new().fields();
/// Sends accept no query parameters.
pub const NONE: Policy = Policy::NONE;
/// Shared handler dependencies, with no Debug/Serialize path for secrets.
pub struct Api {
    db: Db,
    outbox: Outbox,
    core: core_client::Client,
    settings: NotifySettings,
    verifier: Verifier,
    token: Secret<String>,
    admission: Live<bool>,
    roots: tls::Roots,
}
impl Api {
    /// Wires one coherent source graph; startup loads/checks dependencies separately.
    pub fn new(
        db: Db,
        outbox: Outbox,
        core: core_client::Client,
        settings: NotifySettings,
        verifier: Verifier,
        token: Secret<String>,
        roots: tls::Roots,
    ) -> Arc<Self> {
        Self::new_gated(
            db,
            outbox,
            core,
            settings,
            verifier,
            token,
            Live::from_fn(|| true),
            roots,
        )
    }
    /// The process keeps admission closed until every startup check has succeeded.
    #[allow(clippy::too_many_arguments)]
    pub fn new_gated(
        db: Db,
        outbox: Outbox,
        core: core_client::Client,
        settings: NotifySettings,
        verifier: Verifier,
        token: Secret<String>,
        admission: Live<bool>,
        roots: tls::Roots,
    ) -> Arc<Self> {
        Arc::new(Self {
            db,
            outbox,
            core,
            settings,
            verifier,
            token,
            admission,
            roots,
        })
    }
    /// Live shared request-body reader for the service wrapper, including tenant overrides.
    pub fn body_limit(self: &Arc<Self>) -> kn_service::BodyLimit {
        let api = self.clone();
        kn_service::BodyLimit::per_request(move |parts| {
            let api = api.clone();
            let tenant = api
                .verifier
                .verify(&parts.headers, &parts.method, &parts.uri)
                .ok()
                .and_then(|assertion| TenantId::from_uuid(assertion.tenant).ok());
            async move {
                match tenant {
                    Some(tenant) => api
                        .settings
                        .tenant(tenant)
                        .await
                        .map(|values| values.body_bytes())
                        .unwrap_or_else(|_| api.settings.platform().body_bytes()),
                    None => api.settings.platform().body_bytes(),
                }
            }
        })
    }
    async fn caller(
        &self,
        parts: &Parts,
        slug: &str,
        permission: &str,
    ) -> Result<Caller, ApiError> {
        let assertion = self
            .verifier
            .verify(&parts.headers, &parts.method, &parts.uri)
            .map_err(|_| ApiError::unauthorized())?;
        if !self.admission.get() {
            return Err(unavailable());
        }
        let tenant_id =
            TenantId::from_uuid(assertion.tenant).map_err(|_| ApiError::unauthorized())?;
        let user = assertion.subject.ok_or_else(ApiError::unauthorized)?;
        let tenant = self
            .core
            .tenant(assertion.tenant, self.settings.platform().core_timeout())
            .await
            .map_err(|_| unavailable())?
            .ok_or_else(tenant_missing)?;
        if tenant.slug != slug {
            return Err(ApiError::unauthorized());
        }
        if tenant.status != "ACTIVE" {
            return Err(tenant_missing());
        }
        let values = self
            .settings
            .tenant(tenant_id)
            .await
            .map_err(|_| unavailable())?;
        let principal = self
            .core
            .principal(tenant.id, user, values.core_timeout())
            .await
            .map_err(|_| unavailable())?
            .ok_or_else(forbidden)?;
        if principal.status != "ACTIVE"
            || !principal
                .system_permissions
                .iter()
                .any(|held| held == permission)
        {
            return Err(forbidden());
        }
        Ok(Caller {
            tenant_id,
            tenant,
            user,
            values,
        })
    }
    /// Renders `send` with the variant its locale chooses. With `refuse_secrets` (a flow's send,
    /// kn-dev spec p3/10 C7) a key whose variants have a secret variable is refused at
    /// `templateKey` before anything renders: a run's state keeps every value it was given.
    async fn render(
        &self,
        send: &admission::Send,
        tenant: &core_client::Tenant,
        values: &Values,
        refuse_secrets: bool,
    ) -> Result<(String, i64, template::Rendered), ApiError> {
        let candidates = locale::candidates(
            send.locale.as_deref(),
            &values.user_locale(),
            &values.default_locale(),
        )
        .map_err(|_| unknown_template())?;
        let variants = self
            .core
            .templates(tenant.id, &send.key, &candidates, values.core_timeout())
            .await
            .map_err(|_| unavailable())?
            .ok_or_else(unknown_template)?;
        if refuse_secrets
            && variants
                .iter()
                .any(|variant| tools::secret(&variant.variables))
        {
            return Err(core_metadata::WriteError::Validation(vec![
                core_metadata::FieldError::new(
                    "templateKey",
                    "secretVariable",
                    "The template has a secret variable and cannot be sent by a flow",
                ),
            ])
            .into());
        }
        let selected = locale::choose(
            variants.iter().map(|variant| variant.locale.as_str()),
            send.locale.as_deref(),
            &values.user_locale(),
            &values.default_locale(),
        )
        .map_err(|_| unavailable())?
        .ok_or_else(unknown_template)?;
        let variant = variants
            .iter()
            .find(|variant| variant.locale == selected)
            .ok_or_else(unavailable)?;
        if variant.variables.get("type").and_then(Value::as_str) != Some("object")
            || !core_catalogs::json_schema::check_schema(&variant.variables, values.regex_limit())
                .is_empty()
        {
            return Err(unavailable());
        }
        admission::variables(
            &variant.variables,
            send.variables.expose(),
            values.regex_limit(),
        )?;
        let rendered = template::render(
            template::Sources {
                subject: &variant.subject,
                html: &variant.html,
                text: variant.text.as_deref(),
            },
            template::Context {
                tenant_name: &tenant.name,
                tenant_slug: &tenant.slug,
                recipient: &send.recipient,
                variables: send.variables.expose(),
            },
            kn_template::Limits {
                fuel: values.fuel(),
                max_bytes: values.message_bytes(),
            },
        )
        .map_err(|error| {
            let part = match error {
                template::Error::Part {
                    part: kn_template::Part::Subject,
                    ..
                } => "subject",
                template::Error::Part {
                    part: kn_template::Part::Html,
                    ..
                } => "html",
                template::Error::Part {
                    part: kn_template::Part::Text,
                    ..
                } => "text",
                _ => "subject",
            };
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "TEMPLATE_RENDER_FAILED",
                "Template rendering failed",
            )
            .with_source(Source::Pointer("/data/attributes/templateKey".to_owned()))
            .with_meta(serde_json::Map::from_iter([(
                "part".to_owned(),
                part.into(),
            )]))
        })?;
        Ok((variant.locale.clone(), variant.version, rendered))
    }
}
struct Caller {
    tenant_id: TenantId,
    tenant: core_client::Tenant,
    user: Uuid,
    values: Values,
}
fn unavailable() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "SERVICE_UNAVAILABLE",
        "Notification dependency unavailable",
    )
}
fn forbidden() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "FORBIDDEN",
        "The active user must hold the required email permission",
    )
}
fn tenant_missing() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "TENANT_NOT_FOUND",
        "Active tenant not found",
    )
}
fn unknown_template() -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "UNKNOWN_TEMPLATE",
        "No matching template locale exists",
    )
    .with_source(Source::Pointer("/data/attributes/templateKey".to_owned()))
}
fn not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "NOT_FOUND",
        "Email message not found",
    )
}
fn context(parts: &Parts, slug: &str) -> Context {
    Context {
        request_id: parts
            .extensions
            .get::<RequestId>()
            .cloned()
            .unwrap_or_else(RequestId::generate),
        path: if slug.is_empty() {
            parts.uri.path().to_owned()
        } else {
            parts
                .uri
                .path()
                .strip_prefix(&format!("/{slug}"))
                .unwrap_or(parts.uri.path())
                .to_owned()
        },
        links: LinkBuilder::new(slug),
        retry_after_secs: 1,
    }
}
/// The shared process body guard uses the same tenant-relative JSON:API context as handlers.
pub async fn payload_too_large(
    large: kn_service::PayloadTooLarge,
    request_id: RequestId,
    uri: axum::http::Uri,
) -> Response {
    let path = uri.path();
    let resource = path
        .strip_prefix('/')
        .and_then(|path| path.split_once('/'))
        .filter(|(_, tail)| *tail == "api/notify" || tail.starts_with("api/notify/"));
    let (slug, path) = resource.map_or(("", path.to_owned()), |(slug, tail)| {
        (slug, format!("/{tail}"))
    });
    Context {
        request_id,
        path,
        links: LinkBuilder::new(slug),
        retry_after_secs: 1,
    }
    .error(ApiError::payload_too_large(large.max_bytes))
}

fn error(context: &Context, error: ApiError) -> Response {
    let mut response = context.error(error);
    if response.status() == StatusCode::SERVICE_UNAVAILABLE {
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
    }
    response
}
async fn bytes(body: axum::body::Body, max: u64) -> Result<Bytes, ApiError> {
    to_bytes(body, usize::try_from(max).unwrap_or(usize::MAX))
        .await
        .map_err(|_| ApiError::payload_too_large(max))
}
/// Public routes include a module fallback so an all-in-one Core generic collection route
/// cannot accidentally receive a request whose assertion audience is kn-notify.
pub fn public(state: Arc<Api>) -> Routes {
    Routes::new()
        .get_api("/{slug}/api/notify/email-messages", &LIST, list)
        .post_api("/{slug}/api/notify/email-messages", &NONE, send)
        .get_api("/{slug}/api/notify/email-messages/{id}", &GET, get)
        .get_api("/{slug}/api/notify", &NONE, missing)
        .post_api("/{slug}/api/notify", &NONE, missing)
        .patch_api("/{slug}/api/notify", &NONE, missing)
        .delete_api("/{slug}/api/notify", &NONE, missing)
        .get_api("/{slug}/api/notify/{*path}", &NONE, missing)
        .post_api("/{slug}/api/notify/{*path}", &NONE, missing)
        .patch_api("/{slug}/api/notify/{*path}", &NONE, missing)
        .delete_api("/{slug}/api/notify/{*path}", &NONE, missing)
        .method_not_allowed_fallback(method_not_allowed)
        .with_state(state)
}
/// The internal port never accepts a signed public assertion as internal authorization.
pub fn internal(state: Arc<Api>) -> Routes {
    Routes::new()
        .post(INTERNAL_PATH, internal_send)
        .post(CREDENTIAL_TESTS_PATH, credential_tests)
        .post(JOB_RUNS_PATH, job_runs)
        .post(tools::PATH, flow_tool_calls)
        .with_state(state)
}
/// Constant route shared by the inventory and the split listener.
pub const INTERNAL_PATH: &str = "/internal/notify/send";
/// Core's `smtp-login` credential test (kn-dev spec p3/05 C17).
pub const CREDENTIAL_TESTS_PATH: &str = "/internal/notify/credential-tests";
/// The module job port (kn-dev spec p3/04 C15): core runs the module's job types here.
pub const JOB_RUNS_PATH: &str = "/internal/jobs/runs";
/// Internal-only router. The process supplies readiness, health and shutdown handling.
pub fn internal_router(state: Arc<Api>) -> axum::Router {
    axum::Router::new()
        .route(INTERNAL_PATH, axum::routing::post(internal_send))
        .route(CREDENTIAL_TESTS_PATH, axum::routing::post(credential_tests))
        .route(JOB_RUNS_PATH, axum::routing::post(job_runs))
        .route(tools::PATH, axum::routing::post(flow_tool_calls))
        .with_state(state)
}
async fn list(
    State(api): State<Arc<Api>>,
    Path(slug): Path<String>,
    params: QueryParams,
    request: Request,
) -> Response {
    let (parts, _) = request.into_parts();
    let context = context(&parts, &slug);
    let result = async {
        let caller = api.caller(&parts, &slug, "VIEW_EMAIL_LOG").await?;
        let (default, max) = caller.values.page_sizes();
        let query = email_log::Query::parse(&params, default, max)?;
        let scope = store::scope(caller.tenant_id);
        let mut tx = api
            .db
            .begin_tenant(&scope)
            .await
            .map_err(|_| unavailable())?;
        let document = email_log::page(&mut tx, &context.links, &query).await?;
        tx.commit().await.map_err(|_| unavailable())?;
        Ok::<_, ApiError>(document)
    }
    .await;
    match result {
        Ok(document) => context.document(StatusCode::OK, &document),
        Err(failure) => error(&context, failure),
    }
}
async fn get(
    State(api): State<Arc<Api>>,
    Path((slug, id)): Path<(String, String)>,
    params: QueryParams,
    request: Request,
) -> Response {
    let (parts, _) = request.into_parts();
    let context = context(&parts, &slug);
    let result = async {
        let caller = api.caller(&parts, &slug, "VIEW_EMAIL_LOG").await?;
        let id = Uuid::parse_str(&id).map_err(|_| not_found())?;
        let scope = store::scope(caller.tenant_id);
        let mut tx = api
            .db
            .begin_tenant(&scope)
            .await
            .map_err(|_| unavailable())?;
        let document = email_log::one(&mut tx, id, &context.links, &params)
            .await?
            .ok_or_else(not_found)?;
        tx.commit().await.map_err(|_| unavailable())?;
        Ok::<_, ApiError>(document)
    }
    .await;
    match result {
        Ok(document) => context.document(StatusCode::OK, &json!({"data":document})),
        Err(failure) => error(&context, failure),
    }
}
async fn send(State(api): State<Arc<Api>>, Path(slug): Path<String>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let context = context(&parts, &slug);
    let result = async {
        let assertion = api
            .verifier
            .verify(&parts.headers, &parts.method, &parts.uri)
            .map_err(|_| ApiError::unauthorized())?;
        if assertion.subject.is_none() {
            return Err(ApiError::unauthorized());
        }
        let typed = TenantId::from_uuid(assertion.tenant).map_err(|_| ApiError::unauthorized())?;
        let admission_values = api
            .settings
            .tenant(typed)
            .await
            .map_err(|_| unavailable())?;
        let input = admission::public(
            &bytes(body, admission_values.body_bytes()).await?,
            admission_values.variable_bytes(),
        )?;
        let caller = api.caller(&parts, &slug, "SEND_EMAIL").await?;
        let scope = store::scope(caller.tenant_id);
        let mut tx = api
            .db
            .begin_tenant(&scope)
            .await
            .map_err(|_| unavailable())?;
        store::lock(&mut tx).await.map_err(|_| unavailable())?;
        if let Some(delay) =
            store::rate_delay(&mut tx, store::Cap::Api, caller.values.hourly_limit())
                .await
                .map_err(|_| unavailable())?
        {
            tx.rollback().await.map_err(|_| unavailable())?;
            let mut response = error(
                &context,
                ApiError::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    "SEND_LIMIT_EXCEEDED",
                    "Public email send limit exceeded",
                ),
            );
            response.headers_mut().insert(
                header::RETRY_AFTER,
                HeaderValue::from(delay.as_secs().max(1)),
            );
            return Ok(response);
        }
        let (locale, version, rendered) = api
            .render(&input, &caller.tenant, &caller.values, false)
            .await?;
        let id = Uuid::now_v7();
        let (_, pending) = store::enqueue(
            &mut tx,
            &api.outbox,
            store::New {
                id,
                recipient: &input.recipient,
                template_key: &input.key,
                locale: &locale,
                version,
                rendered: &rendered,
                source: "api",
                idempotency_key: None,
                record: input
                    .record
                    .as_ref()
                    .map(|record| (record.kind.as_str(), record.id)),
                sent_by: Some(caller.user),
                flow_run: None,
            },
            &EventContext {
                correlation_id: Some(context.request_id.as_str().to_owned()),
                user_id: Some(caller.user),
            },
        )
        .await
        .map_err(|_| unavailable())?;
        let document = email_log::one(&mut tx, id, &context.links, &QueryParams::default())
            .await?
            .ok_or_else(unavailable)?;
        api.outbox
            .commit(tx, vec![pending])
            .await
            .map_err(|_| unavailable())?;
        metrics::transition("api", "QUEUED");
        let mut response = context.document(StatusCode::CREATED, &json!({"data":document}));
        let location = context
            .links
            .path(&["notify", "email-messages", &id.to_string()]);
        response.headers_mut().insert(
            header::LOCATION,
            HeaderValue::from_str(&location).map_err(|_| unavailable())?,
        );
        Ok::<_, ApiError>(response)
    }
    .await;
    match result {
        Ok(response) => response,
        Err(failure) => error(&context, failure),
    }
}
fn internal_error(context: &Context, failure: ApiError) -> Response {
    let mut status = StatusCode::BAD_REQUEST;
    let objects: Vec<_> = failure
        .errors()
        .into_iter()
        .map(|value| {
            let current = value["status"]
                .as_str()
                .and_then(|status| status.parse::<u16>().ok())
                .and_then(|status| StatusCode::from_u16(status).ok())
                .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
            status = current;
            let mut object = kn_jsonapi::ErrorObject::new(
                current,
                value["code"].as_str().unwrap_or("INTERNAL_ERROR"),
                value["detail"]
                    .as_str()
                    .unwrap_or("Notification request failed"),
            )
            .with_title(value["title"].as_str().unwrap_or("Error"));
            if let Some(pointer) = value["source"]["pointer"].as_str() {
                let pointer = pointer.strip_prefix("/data/attributes").unwrap_or(pointer);
                object = object.with_source(Source::Pointer(pointer.to_owned()));
            }
            if let Some(meta) = value["meta"].as_object() {
                object = object.with_meta_map(meta.clone());
            }
            object
        })
        .collect();
    let mut response = kn_jsonapi::errors(
        status,
        &objects,
        &kn_jsonapi::ErrorMeta {
            request_id: Some(context.request_id.as_str()),
            path: Some(&context.path),
        },
    )
    .into_response();
    if status == StatusCode::SERVICE_UNAVAILABLE {
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
    }
    response
}
async fn internal_send(State(api): State<Arc<Api>>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    if !kn_service::is_internal_caller(&parts.headers, &api.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let context = context(&parts, "");
    let result = async {
        if !api.admission.get() {
            return Err(unavailable());
        }
        let input = admission::internal(
            &bytes(body, api.settings.platform().body_bytes()).await?,
            api.settings.platform().variable_bytes(),
        )?;
        let tenant = api
            .core
            .tenant(input.tenant, api.settings.platform().core_timeout())
            .await
            .map_err(|_| unavailable())?
            .ok_or_else(tenant_missing)?;
        if tenant.status != "ACTIVE" {
            return Err(tenant_missing());
        }
        let typed = TenantId::from_uuid(tenant.id).map_err(|_| tenant_missing())?;
        let values = api
            .settings
            .tenant(typed)
            .await
            .map_err(|_| unavailable())?;
        let scope = store::scope(typed);
        let mut tx = api
            .db
            .begin_tenant(&scope)
            .await
            .map_err(|_| unavailable())?;
        store::lock(&mut tx).await.map_err(|_| unavailable())?;
        if let Some(key) = &input.idempotency
            && let Some(summary) = store::replay(&mut tx, &input.source, key.expose())
                .await
                .map_err(|_| unavailable())?
        {
            tx.commit().await.map_err(|_| unavailable())?;
            return Ok((StatusCode::OK, axum::Json(summary)).into_response());
        }
        let (locale, version, rendered) = api.render(&input.send, &tenant, &values, false).await?;
        let (summary, pending) = store::enqueue(
            &mut tx,
            &api.outbox,
            store::New {
                id: Uuid::now_v7(),
                recipient: &input.send.recipient,
                template_key: &input.send.key,
                locale: &locale,
                version,
                rendered: &rendered,
                source: &input.source,
                idempotency_key: input.idempotency.as_ref().map(|key| key.expose().as_str()),
                record: input
                    .send
                    .record
                    .as_ref()
                    .map(|record| (record.kind.as_str(), record.id)),
                sent_by: None,
                flow_run: None,
            },
            &EventContext {
                correlation_id: Some(context.request_id.as_str().to_owned()),
                user_id: None,
            },
        )
        .await
        .map_err(|_| unavailable())?;
        api.outbox
            .commit(tx, vec![pending])
            .await
            .map_err(|_| unavailable())?;
        metrics::transition(&input.source, "QUEUED");
        Ok::<_, ApiError>((StatusCode::CREATED, axum::Json(summary)).into_response())
    }
    .await;
    match result {
        Ok(response) => response,
        Err(failure) => internal_error(&context, failure),
    }
}
/// Tests an opened `smtp-login` credential against the relay (spec p3/05 C17). Token first; the
/// body and the relay's replies are never logged; the answer is `no-store`.
async fn credential_tests(State(api): State<Arc<Api>>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    if !kn_service::is_internal_caller(&parts.headers, &api.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let context = context(&parts, "");
    let result = async {
        if !api.admission.get() {
            return Err(unavailable());
        }
        let values = api.settings.platform();
        let bytes = bytes(body, values.body_bytes()).await?;
        let request = credential_test::parse(&bytes)
            .map_err(|detail| ApiError::new(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail))?;
        drop(bytes);
        let relay = values.relay();
        let settings = relay.settings();
        let (code, duration) =
            credential_test::run(&request, settings.port, settings.tls, &api.roots).await;
        let mut response = (
            StatusCode::OK,
            axum::Json(credential_test::answer(code, duration)),
        )
            .into_response();
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        Ok::<_, ApiError>(response)
    }
    .await;
    match result {
        Ok(response) => response,
        Err(failure) => {
            let mut response = internal_error(&context, failure);
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            response
        }
    }
}
/// A run core's scheduler queued (kn-protocol `job-run.v1`).
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct JobRun {
    #[allow(dead_code)]
    run_id: Uuid,
    tenant_id: Uuid,
    job_type: String,
    due_at: jiff::Timestamp,
    parameters: Value,
}
/// Runs one of the module's job types for core (kn-dev spec p3/04 C15). Token first; `503` until
/// admitted; `400` for a malformed run, an unknown type or parameters its schema refuses; `404`
/// for an unknown or inactive tenant; else `200 {output}`. The run id is the idempotency key: a
/// retention run repeated deletes nothing twice.
async fn job_runs(State(api): State<Arc<Api>>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    if !kn_service::is_internal_caller(&parts.headers, &api.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let context = context(&parts, "");
    let result = async {
        if !api.admission.get() {
            return Err(unavailable());
        }
        let platform = api.settings.platform();
        let bytes = bytes(body, platform.body_bytes()).await?;
        let run: JobRun = serde_json::from_slice(&bytes).map_err(|_| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "INVALID_PAYLOAD",
                "The body is not a job-run.v1 request",
            )
        })?;
        let _ = run.due_at;
        if run.job_type != retention::JOB_TYPE {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "UNKNOWN_JOB_TYPE",
                "The module has no such job type",
            )
            .with_source(Source::Pointer("/jobType".to_owned())));
        }
        if run
            .parameters
            .as_object()
            .is_none_or(|members| !members.is_empty())
        {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "PARAMETERS_INVALID",
                "The job type takes no parameters",
            )
            .with_source(Source::Pointer("/parameters".to_owned())));
        }
        let tenant = api
            .core
            .tenant(run.tenant_id, platform.core_timeout())
            .await
            .map_err(|_| unavailable())?
            .ok_or_else(tenant_missing)?;
        if tenant.status != "ACTIVE" {
            return Err(tenant_missing());
        }
        let typed = TenantId::from_uuid(tenant.id).map_err(|_| tenant_missing())?;
        let values = api
            .settings
            .tenant(typed)
            .await
            .map_err(|_| unavailable())?;
        let bounds = retention::Bounds::of(&values, &platform);
        let summary = retention::sweep(&api.db, &store::scope(typed), bounds)
            .await
            .map_err(|_| unavailable())?;
        Ok::<_, ApiError>(
            (
                StatusCode::OK,
                axum::Json(json!({"output": summary.output()})),
            )
                .into_response(),
        )
    }
    .await;
    match result {
        Ok(response) => response,
        Err(failure) => internal_error(&context, failure),
    }
}
/// Runs one of the module's flow tools for core's engine (kn-dev spec p3/10 C2): the module tool
/// port. Token first; `503` until admitted, past the call's deadline or while a dependency fails;
/// `400` for a body that is not a `flow-tool-call.v1` request or an unknown tool; `404` for an
/// unknown or inactive tenant; else `200` with the tool's `output` or its named `error`.
async fn flow_tool_calls(State(api): State<Arc<Api>>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    if !kn_service::is_internal_caller(&parts.headers, &api.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let context = context(&parts, "");
    let result = async {
        if !api.admission.get() {
            return Err(unavailable());
        }
        let bytes = bytes(body, api.settings.platform().body_bytes()).await?;
        let call = tools::Call::parse(&bytes)?;
        drop(bytes);
        if !tools::known(&call.tool) || call.tool != tools::EMAIL {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "UNKNOWN_TOOL",
                "The module has no such flow tool",
            )
            .with_source(Source::Pointer("/tool".to_owned())));
        }
        let answer = tokio::time::timeout(call.deadline, api.email(&call))
            .await
            .map_err(|_| unavailable())??;
        Ok::<_, ApiError>((StatusCode::OK, axum::Json(answer)).into_response())
    }
    .await;
    match result {
        Ok(response) => response,
        Err(failure) => internal_error(&context, failure),
    }
}
impl Api {
    /// `notify.email` (kn-dev spec p3/10 C4–C14): one mail of a stored template, queued through
    /// the send of `notify.send` with `source` `flow`. The idempotency key `flow:<callId>` makes a
    /// retried visit answer its first message, uncounted; the flow cap counts flow mail only. No
    /// `SEND_EMAIL` is read: the flow's author chose the template and the recipients.
    async fn email(&self, call: &tools::Call) -> Result<Value, ApiError> {
        let platform = self.settings.platform();
        let input = match admission::tool(&call.parameters, platform.variable_bytes()) {
            Ok(input) => input,
            Err(refused) => return tools::refusal(refused).map(|error| error.answer()),
        };
        let tenant = self
            .core
            .tenant(call.tenant, platform.core_timeout())
            .await
            .map_err(|_| unavailable())?
            .ok_or_else(tenant_missing)?;
        if tenant.status != "ACTIVE" {
            return Err(tenant_missing());
        }
        let typed = TenantId::from_uuid(tenant.id).map_err(|_| tenant_missing())?;
        let values = self
            .settings
            .tenant(typed)
            .await
            .map_err(|_| unavailable())?;
        let key = call.idempotency_key();
        let scope = store::scope(typed);
        let mut tx = self
            .db
            .begin_tenant(&scope)
            .await
            .map_err(|_| unavailable())?;
        store::lock(&mut tx).await.map_err(|_| unavailable())?;
        if let Some(summary) = store::replay(&mut tx, tools::SOURCE, &key)
            .await
            .map_err(|_| unavailable())?
        {
            tx.commit().await.map_err(|_| unavailable())?;
            return Ok(tools::output(&summary));
        }
        if let Some(delay) =
            store::rate_delay(&mut tx, store::Cap::Flow, values.flow_hourly_limit())
                .await
                .map_err(|_| unavailable())?
        {
            tx.rollback().await.map_err(|_| unavailable())?;
            return Ok(tools::ToolError::LimitExceeded(delay.as_secs().max(1)).answer());
        }
        let (locale, version, rendered) =
            match self.render(&input.send, &tenant, &values, true).await {
                Ok(rendered) => rendered,
                Err(refused) => {
                    tx.rollback().await.map_err(|_| unavailable())?;
                    return tools::refusal(refused).map(|error| error.answer());
                }
            };
        let record = match &input.link {
            admission::Link::Run => call.record.as_ref(),
            admission::Link::None => None,
            admission::Link::Given(record) => Some(record),
        };
        let (summary, pending) = store::enqueue(
            &mut tx,
            &self.outbox,
            store::New {
                id: Uuid::now_v7(),
                recipient: &input.send.recipient,
                template_key: &input.send.key,
                locale: &locale,
                version,
                rendered: &rendered,
                source: tools::SOURCE,
                idempotency_key: Some(&key),
                record: record.map(|record| (record.kind.as_str(), record.id)),
                sent_by: call.actor,
                flow_run: Some(call.run_id),
            },
            &EventContext {
                correlation_id: Some(call.run_id.to_string()),
                user_id: call.actor,
            },
        )
        .await
        .map_err(|_| unavailable())?;
        self.outbox
            .commit(tx, vec![pending])
            .await
            .map_err(|_| unavailable())?;
        metrics::transition(tools::SOURCE, "QUEUED");
        Ok(tools::output(&summary))
    }
}
async fn missing(State(api): State<Arc<Api>>, request: Request) -> Response {
    let (parts, _) = request.into_parts();
    let slug = parts.uri.path().split('/').nth(1).unwrap_or_default();
    let context = context(&parts, slug);
    if let Err(failure) =
        kn_jsonapi::negotiate::check(&parts.method, &parts.headers, parts.uri.query(), &NONE)
    {
        return error(&context, ApiError::of(failure));
    }
    if api
        .verifier
        .verify(&parts.headers, &parts.method, &parts.uri)
        .is_err()
    {
        return error(&context, ApiError::unauthorized());
    }
    error(
        &context,
        ApiError::new(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "Notification route not found",
        ),
    )
}
async fn method_not_allowed(State(api): State<Arc<Api>>, request: Request) -> Response {
    let fallback = request
        .extensions()
        .get::<axum::extract::MatchedPath>()
        .is_some_and(|path| {
            path.as_str() == "/{slug}/api/notify" || path.as_str().ends_with("/{*path}")
        });
    if fallback {
        return missing(State(api), request).await;
    }
    let (parts, _) = request.into_parts();
    let slug = parts.uri.path().split('/').nth(1).unwrap_or_default();
    let context = context(&parts, slug);
    if let Err(failure) =
        kn_jsonapi::negotiate::check(&parts.method, &parts.headers, parts.uri.query(), &NONE)
    {
        return error(&context, ApiError::of(failure));
    }
    error(
        &context,
        ApiError::new(
            StatusCode::METHOD_NOT_ALLOWED,
            "METHOD_NOT_ALLOWED",
            "Method not allowed",
        ),
    )
}

#[cfg(test)]
pub(crate) mod tests;

/// Split internal HTTP intake participates in the shared listener lifecycle and deadline.
pub fn internal_listener(api: Arc<Api>, port: u16) -> kn_service::Intake {
    kn_service::Intake::new("notify internal listener", move |ctx| async move {
        let readiness = ctx.readiness.clone();
        let guard = api.clone();
        let router = internal_router(api)
            .layer(axum::middleware::from_fn(
                move |request: Request, next: axum::middleware::Next| {
                    let (readiness, guard) = (readiness.clone(), guard.clone());
                    async move {
                        // Token validation still precedes readiness and body parsing. Health routes are
                        // merged outside this layer and retain the process's normal probe semantics.
                        if !readiness.is_ready()
                            && kn_service::is_internal_caller(request.headers(), &guard.token)
                        {
                            let (parts, _) = request.into_parts();
                            return internal_error(&context(&parts, ""), unavailable());
                        }
                        let mut response = next.run(request).await;
                        if readiness.is_draining() {
                            response
                                .headers_mut()
                                .insert(header::CONNECTION, HeaderValue::from_static("close"));
                        }
                        response
                    }
                },
            ))
            .merge(ctx.health);
        let listener =
            tokio::net::TcpListener::bind(std::net::SocketAddr::from(([0, 0, 0, 0], port))).await?;
        axum::serve(listener, router)
            .with_graceful_shutdown(ctx.stop.cancelled_owned())
            .await
            .map_err(kn_service::BoxError::from)
    })
}
