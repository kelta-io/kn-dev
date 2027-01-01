//! Public JSON:API send/log, and the module protocol core calls with signed native calls (kn-dev
//! spec p4/07 C24): the action `email`, the job `email-log.retention`, the port `kn-notify.send`,
//! the `smtp-login` credential test and the health check, under [`module_calls::BASE_PATH`]. No
//! route accepts `KN_INTERNAL_TOKEN`.
use crate::{
    admission, core_client, credential_test, email_log, locale, metrics, module_calls,
    notifications, ports, push, retention,
    settings::{NotifySettings, Values},
    store, template, tls, tools,
};
use axum::{
    body::{Bytes, to_bytes},
    extract::{MatchedPath, Path, Request, State},
    http::{HeaderValue, StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
};
use core_api::{ApiError, Context};
use kn_config::{Live, Secret};
use kn_db::{Db, TenantId};
use kn_jsonapi::{LinkBuilder, Policy, QueryParams, Source};
use kn_nats::EventContext;
use kn_outbox::Outbox;
use kn_service::{
    RequestId, Routes,
    assertion::{Amr, Verifier},
};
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
/// A route's agent tier (kn-dev spec p8/06 R1; kn-protocol `generated/agent-operations.json`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentTier {
    /// `tier: read`: the only routes that admit a delegated request (R5(e)).
    Read,
    /// `tier: write`.
    Write,
    /// `tier: plan`: a person performs it, carrying out an operation plan (R8, R12).
    Plan,
}
/// Every route with an agent tier: `(method, route path, operationId, tier, contract path)`. The
/// contract path (server `/{tenantSlug}`) is the request digest's `pathTemplate`. The push-device
/// routes are `never` and absent. `tests::agent_tier_matches_the_contract` keeps this the contract.
pub const AGENT_TIERS: &[(&str, &str, &str, AgentTier, &str)] = &[
    (
        "GET",
        "/{slug}/api/notify/channel-usage",
        "listChannelUsage",
        AgentTier::Read,
        "/api/notify/channel-usage",
    ),
    (
        "GET",
        "/{slug}/api/notify/deliveries",
        "listDeliveries",
        AgentTier::Read,
        "/api/notify/deliveries",
    ),
    (
        "GET",
        "/{slug}/api/notify/deliveries/{id}",
        "getDelivery",
        AgentTier::Read,
        "/api/notify/deliveries/{id}",
    ),
    (
        "POST",
        "/{slug}/api/notify/notifications",
        "sendNotification",
        AgentTier::Plan,
        "/api/notify/notifications",
    ),
    (
        "GET",
        "/{slug}/api/notify/email-messages",
        "listEmailMessages",
        AgentTier::Read,
        "/api/notify/email-messages",
    ),
    (
        "POST",
        "/{slug}/api/notify/email-messages",
        "sendEmailMessage",
        AgentTier::Plan,
        "/api/notify/email-messages",
    ),
    (
        "GET",
        "/{slug}/api/notify/email-messages/{id}",
        "getEmailMessage",
        AgentTier::Read,
        "/api/notify/email-messages/{id}",
    ),
    (
        "POST",
        push::api::MESSAGES,
        "sendPushMessage",
        AgentTier::Plan,
        "/api/notify/push-messages",
    ),
    (
        "GET",
        push::api::MESSAGE,
        "getPushMessage",
        AgentTier::Read,
        "/api/notify/push-messages/{id}",
    ),
];
/// The route `method path`'s `(operationId, tier, contract path)`, if it has a tier.
pub fn agent_operation(
    method: &str,
    path: &str,
) -> Option<(&'static str, AgentTier, &'static str)> {
    AGENT_TIERS
        .iter()
        .find(|(m, p, _, _, _)| *m == method && *p == path)
        .map(|(_, _, operation, tier, contract)| (*operation, *tier, *contract))
}
/// Shared handler dependencies, with no Debug/Serialize path for secrets.
pub struct Api {
    pub(crate) db: Db,
    pub(crate) outbox: Outbox,
    core: core_client::Client,
    pub(crate) settings: NotifySettings,
    pub(crate) verifier: Verifier,
    pub(crate) calls: Arc<module_calls::Calls>,
    admission: Live<bool>,
    pub(crate) roots: tls::Roots,
    /// A tenant relay's connector, for a tenant credential's test (kn-dev spec p5/12 C11), and
    /// the SNS certificate and confirmation fetches (kn-dev spec p5/13 C17, C18).
    pub(crate) egress: Option<Arc<kn_egress::Egress>>,
    /// The field-key ring: the unsubscribe token's key domain (kn-dev spec p5/13 C7).
    pub(crate) keys: Arc<core_protection::FieldKeys>,
    /// The SNS verifier and its certificate cache of this replica (C17, kn-sns).
    pub(crate) sns: kn_sns::Verifier,
    /// The push services browsers enroll at (kn-dev spec p6/14 R12, R16).
    pub(crate) web_push: crate::push::web_push::Channel,
}
impl Api {
    /// Wires one coherent source graph; startup loads/checks dependencies separately.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        db: Db,
        outbox: Outbox,
        core: core_client::Client,
        settings: NotifySettings,
        verifier: Verifier,
        calls: Arc<module_calls::Calls>,
        roots: tls::Roots,
        keys: Arc<core_protection::FieldKeys>,
        web_push: crate::push::web_push::Channel,
    ) -> Arc<Self> {
        Self::new_gated(
            db,
            outbox,
            core,
            settings,
            verifier,
            calls,
            Live::from_fn(|| true),
            roots,
            keys,
            web_push,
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
        calls: Arc<module_calls::Calls>,
        admission: Live<bool>,
        roots: tls::Roots,
        keys: Arc<core_protection::FieldKeys>,
        web_push: crate::push::web_push::Channel,
    ) -> Arc<Self> {
        let egress = kn_egress::Egress::new(&roots).ok().map(Arc::new);
        let sns = crate::feedback::verifier(&roots, egress.clone(), settings.clone());
        Arc::new(Self {
            db,
            outbox,
            core,
            settings,
            verifier,
            calls,
            admission,
            roots,
            egress,
            keys,
            sns,
            web_push,
        })
    }
    /// Whether every startup check passed.
    pub(crate) fn admitted(&self) -> bool {
        self.admission.get()
    }
    /// Core's client.
    pub(crate) fn core(&self) -> &core_client::Client {
        &self.core
    }
    /// The tenant of a public route's assertion (kn-dev spec p5/13 C13), when it is `ACTIVE`
    /// and its slug is the path's: `Ok(None)` when it is not, `Err` when core cannot answer.
    pub(crate) async fn active_tenant(&self, tenant: Uuid, slug: &str) -> Result<Option<Uuid>, ()> {
        let found = self
            .core
            .tenant(tenant, self.settings.platform().core_timeout())
            .await
            .map_err(|_| ())?;
        Ok(found
            .filter(|found| found.slug == slug && found.status == "ACTIVE")
            .map(|found| found.id))
    }
    /// The tenant's settings.
    pub(crate) async fn tenant_values(&self, tenant: Uuid) -> Result<Values, ()> {
        let typed = TenantId::from_uuid(tenant).map_err(|_| ())?;
        self.settings.tenant(typed).await.map_err(|_| ())
    }
    /// Live shared request-body reader for the service wrapper, including tenant overrides.
    pub fn body_limit(self: &Arc<Self>) -> kn_service::BodyLimit {
        let api = self.clone();
        kn_service::BodyLimit::per_request(move |parts| {
            let api = api.clone();
            // The two non-JSON:API routes have their own bounds (kn-dev spec p5/13 C9, C14).
            let fixed = public_page_limit(parts.uri.path());
            let tenant = api
                .verifier
                .verify(&parts.headers, &parts.method, &parts.uri)
                .ok()
                .and_then(|assertion| TenantId::from_uuid(assertion.tenant).ok());
            async move {
                if let Some(fixed) = fixed {
                    return fixed;
                }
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
        self.caller_with(parts, slug, Some(permission)).await
    }
    /// The verified caller: an `ACTIVE` user of the URL's `ACTIVE` tenant, holding `permission`
    /// when one is named (a push device is the caller's own: no permission, kn-dev spec p8/02).
    pub(crate) async fn caller_with(
        &self,
        parts: &Parts,
        slug: &str,
        permission: Option<&str>,
    ) -> Result<Caller, ApiError> {
        let assertion = self
            .verifier
            .verify(&parts.headers, &parts.method, &parts.uri)
            .map_err(|_| ApiError::unauthorized())?;
        if !self.admission.get() {
            return Err(unavailable());
        }
        // kn-dev spec p8/06 R5(e): a delegated request reaches only a `read`-tier route, and is
        // decided on the via-keyed meet; every other route refuses it.
        let delegated = assertion.amr == Some(Amr::Delegated);
        if delegated
            && !parts
                .extensions
                .get::<MatchedPath>()
                .and_then(|matched| agent_operation(parts.method.as_str(), matched.as_str()))
                .is_some_and(|(_, tier, _)| tier == AgentTier::Read)
        {
            return Err(forbidden());
        }
        let tenant_id =
            TenantId::from_uuid(assertion.tenant).map_err(|_| ApiError::unauthorized())?;
        let user = assertion.subject.ok_or_else(ApiError::unauthorized)?;
        // Kn-dev spec p9/02 C14: permissions are the bound assignment's; the verifier gives a
        // subject its binding always.
        let binding = assertion.binding.ok_or_else(ApiError::unauthorized)?;
        let assignment = binding.assignment;
        // Kn-dev spec p9/08 R19: the caller's `nid`, `None` at the root (whose id is the tenant's).
        let org_node = (!binding.is_root(assertion.tenant)).then_some(binding.node);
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
        let (principal, read_only) = if delegated {
            let via = assertion.actor.ok_or_else(forbidden)?;
            let read = self
                .core
                .principal_via(tenant.id, user, assignment, via, values.core_timeout())
                .await
                .map_err(|_| unavailable())?
                .ok_or_else(forbidden)?;
            (read.principal, read.read_only_system_permissions)
        } else {
            let principal = self
                .core
                .principal(tenant.id, user, Some(assignment), values.core_timeout())
                .await
                .map_err(|_| unavailable())?
                .ok_or_else(forbidden)?;
            (principal, Vec::new())
        };
        // R4's intent: a `GET` or `HEAD` passes on the read-only meet too, nothing else does.
        let read =
            parts.method == axum::http::Method::GET || parts.method == axum::http::Method::HEAD;
        if principal.status != "ACTIVE"
            || permission.is_some_and(|permission| {
                !principal
                    .system_permissions
                    .iter()
                    .any(|held| held == permission)
                    && !(read && read_only.iter().any(|held| held == permission))
            })
        {
            return Err(forbidden());
        }
        Ok(Caller {
            tenant_id,
            tenant,
            user,
            node: binding.node,

            org_node,
            app: assertion.app,
            web_enrollment: assertion.web_enrollment,
            values,
        })
    }
    /// Renders `send` with the variant its locale chooses, and the brand at its node (kn-dev
    /// spec p9/08 R18: core's template read takes `orgNode`; `None` is the root). With `refuse_secrets` (a flow's send,
    /// kn-dev spec p3/10 C7; a port caller that is not a system module, p4/07 C22) a key whose
    /// variants have a secret variable is refused at `templateKey` before anything renders: a
    /// run's state, or another module, keeps every value it was given.
    pub(crate) async fn render(
        &self,
        send: &admission::Send,
        tenant: &core_client::Tenant,
        values: &Values,
        refuse_secrets: bool,
    ) -> Result<Prepared, ApiError> {
        self.render_stoppable(send, tenant, values, refuse_secrets, None)
            .await
    }
    /// [`Api::render`] of a mail its recipient can stop (kn-dev spec p11/06 R19): `stop` stands in
    /// the parts for the link each attempt mints, as the template's variable [`STOP_URL`], over
    /// whatever the caller said that is.
    pub(crate) async fn render_stoppable(
        &self,
        send: &admission::Send,
        tenant: &core_client::Tenant,
        values: &Values,
        refuse_secrets: bool,
        stop: Option<&str>,
    ) -> Result<Prepared, ApiError> {
        let candidates = locale::candidates(
            send.locale.as_deref(),
            &values.user_locale(),
            &values.default_locale(),
        )
        .map_err(|_| unknown_template())?;
        let core_client::Templates {
            variants, brand, ..
        } = self
            .core
            .templates(
                tenant.id,
                &send.key,
                &candidates,
                send.org_node,
                values.core_timeout(),
            )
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
                    "The template has a secret variable and cannot be sent by this caller",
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
        let mut variables = send.variables.expose().clone();
        if let (Some(stop), Some(object)) = (stop, variables.as_object_mut()) {
            object.insert(STOP_URL.to_owned(), stop.into());
        }
        let variables = Secret::new(variables);
        let rendered = template::render(
            template::Sources {
                subject: &variant.subject,
                html: &variant.html,
                text: variant.text.as_deref(),
            },
            template::Context {
                tenant_name: &tenant.name,
                tenant_slug: &tenant.slug,
                tenant_app_url: &values.tenant_app_url(&tenant.slug),
                tenant_brand: &template::Brand::checked(
                    brand.logo_url.as_deref(),
                    brand.primary_color.as_deref(),
                )
                .named(brand.name.as_deref()),
                recipient: &send.recipient,
                variables: variables.expose(),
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
        let tenant_brand =
            template::Brand::checked(brand.logo_url.as_deref(), brand.primary_color.as_deref())
                .named(brand.name.as_deref());
        Ok(Prepared {
            locale: variant.locale.clone(),
            version: variant.version,
            rendered,
            bulk: !variant.transactional,
            channels: variant.channels.clone(),
            category: variant.category.clone(),
            brand: tenant_brand,
        })
    }
    /// The suppression that stops a message to `recipient` (kn-dev spec p5/13 C3): core's
    /// lookup of the lower-cased address, within `notify.core-call.timeout-ms`; a `BOUNCE` stops
    /// all mail, any other reason bulk mail only. A failed read fails the send (`503`).
    pub(crate) async fn suppression(
        &self,
        tenant: Uuid,
        recipient: &Secret<String>,
        bulk: bool,
        values: &Values,
    ) -> Result<Option<core_client::Reason>, ApiError> {
        self.suppression_that(tenant, recipient, values, |reason| reason.stops(bulk))
            .await
    }
    /// [`Api::suppression`], for mail with a rule of its own about which reason `stops` it.
    pub(crate) async fn suppression_that(
        &self,
        tenant: Uuid,
        recipient: &Secret<String>,
        values: &Values,
        stops: impl FnOnce(core_client::Reason) -> bool,
    ) -> Result<Option<core_client::Reason>, ApiError> {
        let address = recipient.expose().to_ascii_lowercase();
        let reason = self
            .core
            .suppression(tenant, &address, values.core_timeout())
            .await
            .map_err(|_| unavailable())?;
        Ok(reason.filter(|reason| stops(*reason)))
    }
}
/// The template variable that holds the link that stops what the mail is part of.
pub const STOP_URL: &str = "stopUrl";

/// A rendered send (`Api::render`).
pub(crate) struct Prepared {
    /// The variant's locale.
    pub locale: String,
    /// The variant's history version.
    pub version: i64,
    /// The rendered parts.
    pub rendered: template::Rendered,
    /// The variant is `transactional: false` (kn-dev spec p5/13 C2).
    pub bulk: bool,
    /// The variant's per-channel part sources (kn-dev spec p10/13 R9).
    pub channels: Option<Value>,
    /// The variant's explicit category (R13).
    pub category: Option<String>,
    /// The checked brand every channel part renders with (R12).
    pub brand: template::Brand,
}
pub(crate) struct Caller {
    pub(crate) tenant_id: TenantId,
    pub(crate) tenant: core_client::Tenant,
    pub(crate) user: Uuid,
    /// The node the caller's assertion is bound to (`nid`): the node its events name (kn-dev
    /// spec p9/06 R36).
    pub(crate) node: Uuid,

    /// The node of the caller's binding (`nid`, kn-dev spec p9/08 R19); `None` at the root.
    pub(crate) org_node: Option<Uuid>,
    /// Client id from the verified connected-app assertion, when one is present.
    pub(crate) app: Option<String>,
    /// Only the exact app-authenticated browser POST carries this signed proof.
    pub(crate) web_enrollment: Option<kn_service::assertion::web_enrollment::Proof>,
    pub(crate) values: Values,
}
pub(crate) fn unavailable() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "SERVICE_UNAVAILABLE",
        "Notification dependency unavailable",
    )
}
pub(crate) fn forbidden() -> ApiError {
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
pub(crate) fn context(parts: &Parts, slug: &str) -> Context {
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
/// The body bound of `/{slug}/notify/unsubscribe` and `/{slug}/notify/ses-feedback`.
fn public_page_limit(path: &str) -> Option<u64> {
    let (_, tail) = path.strip_prefix('/')?.split_once('/')?;
    match tail {
        "notify/unsubscribe" => Some(crate::unsubscribe::MAX_BODY as u64),
        "notify/ses-feedback" => Some(crate::feedback::MAX_BODY as u64),
        _ => None,
    }
}
/// The shared process body guard uses the same tenant-relative JSON:API context as handlers.
pub async fn payload_too_large(
    large: kn_service::PayloadTooLarge,
    request_id: RequestId,
    uri: axum::http::Uri,
) -> Response {
    let path = uri.path();
    if public_page_limit(path).is_some() {
        // A `413` with no body (kn-dev spec p5/13 C9, C14).
        if path.ends_with("/unsubscribe") {
            crate::metrics::unsubscribe("POST", "too_large");
        }
        return (StatusCode::PAYLOAD_TOO_LARGE, axum::body::Body::empty()).into_response();
    }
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

pub(crate) fn error(context: &Context, error: ApiError) -> Response {
    let mut response = context.error(error);
    if response.status() == StatusCode::SERVICE_UNAVAILABLE {
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
    }
    response
}
pub(crate) async fn bytes(body: axum::body::Body, max: u64) -> Result<Bytes, ApiError> {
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
        // Push (kn-dev spec p8/02 R52; kn-protocol `openapi/notify/push.yaml`).
        .get_api(push::api::WEB_PUSH_KEYS, &NONE, push::api::web_push_key)
        .get_api(push::api::DEVICES, &NONE, push::api::list_devices)
        .post_api(push::api::DEVICES, &NONE, push::api::register_device)
        .delete_api(push::api::DEVICE, &NONE, push::api::delete_device)
        .post_api(push::api::MESSAGES, &NONE, push::api::send)
        .get_api(push::api::MESSAGE, &NONE, push::api::get_message)
        // Channels (kn-dev spec p10/13; kn-protocol `openapi/notify/{notifications,deliveries,inbox}.yaml`).
        .post_api(
            notifications::api::NOTIFICATIONS,
            &NONE,
            notifications::api::send,
        )
        .get_api(
            notifications::api::DELIVERIES,
            &NONE,
            notifications::api::list_deliveries,
        )
        .get_api(
            notifications::api::DELIVERY,
            &NONE,
            notifications::api::get_delivery,
        )
        .post_api(
            notifications::api::INBOX_READS,
            &NONE,
            notifications::api::inbox_reads,
        )
        .get_api(
            notifications::api::CHANNEL_USAGE,
            &NONE,
            notifications::api::channel_usage,
        )
        .post_api(
            notifications::api::VERIFICATIONS,
            &NONE,
            notifications::api::start_verification,
        )
        .patch_api(
            notifications::api::VERIFICATION,
            &NONE,
            notifications::api::confirm_verification,
        )
        .get_api("/{slug}/api/notify", &NONE, missing)
        .post_api("/{slug}/api/notify", &NONE, missing)
        .patch_api("/{slug}/api/notify", &NONE, missing)
        .delete_api("/{slug}/api/notify", &NONE, missing)
        .get_api("/{slug}/api/notify/{*path}", &NONE, missing)
        .post_api("/{slug}/api/notify/{*path}", &NONE, missing)
        .patch_api("/{slug}/api/notify/{*path}", &NONE, missing)
        .delete_api("/{slug}/api/notify/{*path}", &NONE, missing)
        .method_not_allowed_fallback(method_not_allowed)
        // Not JSON:API: RFC 8058's form post and SNS's HTTP delivery (kn-dev spec p5/13 C13).
        // The GET route answers HEAD too.
        .get(crate::unsubscribe::PATH, crate::unsubscribe::page)
        .post(crate::unsubscribe::PATH, crate::unsubscribe::unsubscribe)
        .post(crate::feedback::PATH, crate::feedback::ses_feedback)
        // kn-dev spec p8/06 R8, R12: before every handler, keeping the route table.
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::operation_plans::gate,
        ))
        .with_state(state)
}
/// The module protocol (kn-dev spec p4/07 C24), under [`module_calls::BASE_PATH`]: what core's
/// native calls reach. Each route verifies the call before anything else, and no route takes
/// `KN_INTERNAL_TOKEN`. Split: on the internal listener; `kn serve`: the shared loopback.
pub fn modules(state: Arc<Api>) -> Routes {
    Routes::new()
        .get(HEALTH_PATH, module_health)
        .post(tools::PATH, action_email)
        .post(JOB_PATH, job_retention)
        .post(INBOX_JOB_PATH, job_inbox_retention)
        .post(DELIVERIES_JOB_PATH, job_deliveries_retention)
        .post(ports::PATH, port_send)
        .post(ports::STATUSES_PATH, port_statuses)
        .post(notifications::ops::ACTION_PATH, action_notify)
        .post(ports::NOTIFY_PATH, port_notify)
        .post(ports::REPORT_PATH, port_report)
        .post(CREDENTIAL_TEST_PATH, credential_test)
        .post(FCM_CREDENTIAL_TEST_PATH, fcm_credential_test)
        .with_state(state)
}
/// The health check (spec p4/04 C30's answer).
pub const HEALTH_PATH: &str = "/modules/kn-notify/health";
/// The native job `email-log.retention` (kn-dev spec p4/07 C21).
pub const JOB_PATH: &str = "/modules/kn-notify/jobs/email-log.retention";
/// The `smtp-login` credential test (kn-dev spec p4/07 C23), a platform-scope call.
pub const CREDENTIAL_TEST_PATH: &str = "/modules/kn-notify/credential-tests/smtp-login";
/// The native job `inbox.retention` (kn-dev spec p10/13 R34).
pub const INBOX_JOB_PATH: &str = "/modules/kn-notify/jobs/inbox.retention";
/// The native job `deliveries.retention` (kn-dev spec p10/13 R48).
pub const DELIVERIES_JOB_PATH: &str = "/modules/kn-notify/jobs/deliveries.retention";
/// The `fcm-service-account` credential test (kn-dev spec p10/13 R40), a platform-scope call.
pub const FCM_CREDENTIAL_TEST_PATH: &str =
    "/modules/kn-notify/credential-tests/fcm-service-account";
/// The job's key in the manifest.
pub const JOB_KEY: &str = "email-log.retention";
/// The internal listener's router: the module protocol. The process supplies readiness, health
/// and shutdown handling.
pub fn modules_router(state: Arc<Api>) -> axum::Router {
    axum::Router::new()
        .route(HEALTH_PATH, axum::routing::get(module_health))
        .route(tools::PATH, axum::routing::post(action_email))
        .route(JOB_PATH, axum::routing::post(job_retention))
        .route(INBOX_JOB_PATH, axum::routing::post(job_inbox_retention))
        .route(
            DELIVERIES_JOB_PATH,
            axum::routing::post(job_deliveries_retention),
        )
        .route(ports::PATH, axum::routing::post(port_send))
        .route(ports::STATUSES_PATH, axum::routing::post(port_statuses))
        .route(
            notifications::ops::ACTION_PATH,
            axum::routing::post(action_notify),
        )
        .route(ports::NOTIFY_PATH, axum::routing::post(port_notify))
        .route(ports::REPORT_PATH, axum::routing::post(port_report))
        .route(CREDENTIAL_TEST_PATH, axum::routing::post(credential_test))
        .route(
            FCM_CREDENTIAL_TEST_PATH,
            axum::routing::post(fcm_credential_test),
        )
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
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-notify:api"))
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
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-notify:api"))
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
        let mut input = admission::public(
            &bytes(body, admission_values.body_bytes()).await?,
            admission_values.variable_bytes(),
        )?;
        let caller = api.caller(&parts, &slug, "SEND_EMAIL").await?;
        // Kn-dev spec p9/08 R19: a public send is the caller's node's mail.
        input.org_node = caller.org_node;
        let scope = store::scope(caller.tenant_id);
        let mut tx = api
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-notify:api"))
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
        let Prepared {
            locale,
            version,
            rendered,
            bulk,
            ..
        } = api
            .render(&input, &caller.tenant, &caller.values, false)
            .await?;
        let suppressed = api
            .suppression(caller.tenant.id, &input.recipient, bulk, &caller.values)
            .await?;
        let id = Uuid::now_v7();
        let (summary, pending) = store::enqueue(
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
                module: None,
                idempotency_key: None,
                record: input
                    .record
                    .as_ref()
                    .map(|record| (record.kind.as_str(), record.id)),
                sent_by: Some(caller.user),
                flow_run: None,
                bulk,
                suppressed,
                headers: None,
                message_id: None,
                org_node: input.org_node,
            },
            &EventContext {
                correlation_id: Some(context.request_id.as_str().to_owned()),
                user_id: Some(caller.user),
                org_node: Some(caller.node),
            },
        )
        .await
        .map_err(|_| unavailable())?;
        let document = email_log::one(&mut tx, id, &context.links, &QueryParams::default())
            .await?
            .ok_or_else(unavailable)?;
        api.outbox
            .commit(tx, pending.into_iter().collect())
            .await
            .map_err(|_| unavailable())?;
        metrics::transition("api", metrics::status(&summary));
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
impl Api {
    /// Admits one module call (kn-dev spec p4/07 C18): M1–M3 from the headers, so a refused call
    /// reads no body; then the body, at most the request-body cap; then M1–M14 and the rest of
    /// M13; then the startup gate. A refusal is the answer.
    async fn module_call(
        &self,
        request: Request,
    ) -> Result<(Parts, Bytes, module_calls::Call), Box<Response>> {
        let (parts, body) = request.into_parts();
        self.calls
            .admit(&parts.headers)
            .await
            .map_err(|refused| Box::new(refused.into_response()))?;
        let bytes = bytes(body, self.settings.platform().body_bytes())
            .await
            .map_err(|failure| Box::new(internal_error(&context(&parts, ""), failure)))?;
        let call = self
            .calls
            .verify(&parts, &bytes)
            .await
            .map_err(|refused| Box::new(refused.into_response()))?;
        if !self.admission.get() {
            return Err(Box::new(internal_error(
                &context(&parts, ""),
                unavailable(),
            )));
        }
        Ok((parts, bytes, call))
    }
}
/// A tenant call's tenant. kn-jose refuses `scope` off a credential test, so a tenant route never
/// sees a platform-scope call; one is refused here too.
fn tenant_of(call: module_calls::Call) -> Option<(core_client::Tenant, Option<Uuid>)> {
    let user = call.caller_user();
    call.tenant.map(|tenant| (tenant, user))
}
/// `GET /modules/kn-notify/health`: `200 {"status":"ok"}` once admitted.
async fn module_health(State(api): State<Arc<Api>>, request: Request) -> Response {
    match api.module_call(request).await {
        Ok(_) => (StatusCode::OK, axum::Json(json!({"status": "ok"}))).into_response(),
        Err(response) => *response,
    }
}
/// The action `email` (kn-dev spec p4/07 C20): one task visit of `kn-notify.email`. `503` past
/// the call's deadline or while a dependency fails; `400` for a body that is not an
/// `action-call.v1` request of the action; else `200` with `output` or a named `error`.
async fn action_email(State(api): State<Arc<Api>>, request: Request) -> Response {
    let (parts, bytes, call) = match api.module_call(request).await {
        Ok(admitted) => admitted,
        Err(response) => return *response,
    };
    let context = context(&parts, "");
    let Some((tenant, actor)) = tenant_of(call) else {
        return module_calls::Refused::Unauthorized.into_response();
    };
    let result = async {
        let call = tools::Call::parse(&bytes, tools::ACTION)?;
        drop(bytes);
        let answer = tokio::time::timeout(call.deadline, api.email(&tenant, &call, actor))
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
/// The action `notify` (kn-dev spec p10/13 R27): one task visit of `kn-notify.notify`.
async fn action_notify(State(api): State<Arc<Api>>, request: Request) -> Response {
    let (parts, bytes, call) = match api.module_call(request).await {
        Ok(admitted) => admitted,
        Err(response) => return *response,
    };
    let context = context(&parts, "");
    let Some((tenant, actor)) = tenant_of(call) else {
        return module_calls::Refused::Unauthorized.into_response();
    };
    let result = async {
        let call = tools::Call::parse(&bytes, notifications::ops::ACTION)?;
        drop(bytes);
        let answer = tokio::time::timeout(
            call.deadline,
            notifications::ops::action(&api, &tenant, &call, actor),
        )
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
/// The port `kn-notify.send`'s `notify` (version 4, kn-dev spec p10/13 R27).
async fn port_notify(State(api): State<Arc<Api>>, request: Request) -> Response {
    let (parts, bytes, call) = match api.module_call(request).await {
        Ok(admitted) => admitted,
        Err(response) => return *response,
    };
    let context = context(&parts, "");
    let parsed = ports::Call::parse_notify(&bytes, &call);
    drop(bytes);
    let Some((tenant, sent_by)) = tenant_of(call) else {
        return module_calls::Refused::Unauthorized.into_response();
    };
    let result = async {
        let call = parsed?;
        let answer = tokio::time::timeout(
            call.deadline,
            notifications::ops::port_notify(&api, &tenant, &call, sent_by),
        )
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
/// The port `kn-notify.deliveries`' `report` (R46).
async fn port_report(State(api): State<Arc<Api>>, request: Request) -> Response {
    let (parts, bytes, call) = match api.module_call(request).await {
        Ok(admitted) => admitted,
        Err(response) => return *response,
    };
    let context = context(&parts, "");
    let parsed = ports::Call::parse_report(&bytes, &call);
    drop(bytes);
    let Some((tenant, _)) = tenant_of(call) else {
        return module_calls::Refused::Unauthorized.into_response();
    };
    let result = async {
        let call = parsed?;
        let answer = tokio::time::timeout(
            call.deadline,
            notifications::ops::report(&api, &tenant, &call),
        )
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
/// A job call core's engine sent (kn-protocol `job-call.v1`). Members the module does not read
/// are ignored.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct JobCall {
    run_id: Uuid,
    job: String,
    /// The slot the run is for: the cutoff's base, the same on every attempt of the run.
    due_at: jiff::Timestamp,
    parameters: Value,
    timeout_ms: u64,
}
/// The job `email-log.retention` (kn-dev spec p4/07 C21, spec p3/04 C14): `503` until admitted,
/// past the call's deadline or while a dependency is down (core retries); `400`
/// `INVALID_PAYLOAD` or `PARAMETERS_INVALID` (the job takes `{}`); else `200 {output}`, the
/// shared retention output. The run id is the `Idempotency-Key`: a repeated run deletes nothing
/// twice.
async fn job_retention(State(api): State<Arc<Api>>, request: Request) -> Response {
    let (parts, bytes, call) = match api.module_call(request).await {
        Ok(admitted) => admitted,
        Err(response) => return *response,
    };
    let context = context(&parts, "");
    let idempotency_key = call.idempotency_key.clone();
    let Some((tenant, _)) = tenant_of(call) else {
        return module_calls::Refused::Unauthorized.into_response();
    };
    let result = async {
        let run: JobCall = serde_json::from_slice(&bytes).map_err(|_| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "INVALID_PAYLOAD",
                "The body is not a job-call.v1 request of the retention job",
            )
        })?;
        if run.job != JOB_KEY
            || run.timeout_ms == 0
            || idempotency_key.as_deref() != Some(run.run_id.to_string().as_str())
        {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "INVALID_PAYLOAD",
                "The body is not a job-call.v1 request of the retention job",
            ));
        }
        if run
            .parameters
            .as_object()
            .is_none_or(|members| !members.is_empty())
        {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "PARAMETERS_INVALID",
                "The job takes no parameters",
            )
            .with_source(Source::Pointer("/parameters".to_owned())));
        }
        let platform = api.settings.platform();
        let typed = TenantId::from_uuid(tenant.id).map_err(|_| unavailable())?;
        let values = api
            .settings
            .tenant(typed)
            .await
            .map_err(|_| unavailable())?;
        let bounds = retention::Bounds::of(&values, &platform);
        let summary = tokio::time::timeout(
            std::time::Duration::from_millis(run.timeout_ms),
            retention::sweep(&api.db, &store::scope(typed), bounds, run.due_at),
        )
        .await
        .map_err(|_| unavailable())?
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
/// The job `inbox.retention` (kn-dev spec p10/13 R34): as `email-log.retention`.
async fn job_inbox_retention(State(api): State<Arc<Api>>, request: Request) -> Response {
    channel_retention(api, request, notifications::retention::Kind::Inbox).await
}
/// The job `deliveries.retention` (kn-dev spec p10/13 R48): as `email-log.retention`.
async fn job_deliveries_retention(State(api): State<Arc<Api>>, request: Request) -> Response {
    channel_retention(api, request, notifications::retention::Kind::Deliveries).await
}
async fn channel_retention(
    api: Arc<Api>,
    request: Request,
    kind: notifications::retention::Kind,
) -> Response {
    let (parts, bytes, call) = match api.module_call(request).await {
        Ok(admitted) => admitted,
        Err(response) => return *response,
    };
    let context = context(&parts, "");
    let idempotency_key = call.idempotency_key.clone();
    let Some((tenant, _)) = tenant_of(call) else {
        return module_calls::Refused::Unauthorized.into_response();
    };
    let result = async {
        let invalid = || {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "INVALID_PAYLOAD",
                "The body is not a job-call.v1 request of the retention job",
            )
        };
        let run: JobCall = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        if run.job != kind.key()
            || run.timeout_ms == 0
            || idempotency_key.as_deref() != Some(run.run_id.to_string().as_str())
        {
            return Err(invalid());
        }
        if run
            .parameters
            .as_object()
            .is_none_or(|members| !members.is_empty())
        {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "PARAMETERS_INVALID",
                "The job takes no parameters",
            )
            .with_source(Source::Pointer("/parameters".to_owned())));
        }
        let platform = api.settings.platform();
        let typed = TenantId::from_uuid(tenant.id).map_err(|_| unavailable())?;
        let values = api
            .settings
            .tenant(typed)
            .await
            .map_err(|_| unavailable())?;
        let (bounds, per_user) = notifications::retention::bounds(kind, &values, &platform);
        let summary = tokio::time::timeout(
            std::time::Duration::from_millis(run.timeout_ms),
            notifications::retention::sweep(
                &api.db,
                &store::scope(typed),
                kind,
                bounds,
                per_user,
                run.due_at,
            ),
        )
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| unavailable())?;
        Ok::<_, ApiError>(
            (
                StatusCode::OK,
                axum::Json(json!({"output": notifications::retention::output(&summary)})),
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
/// The port `kn-notify.send`'s `send` ([`ports`]): `400` for a body that is not a `port-call.v1`
/// request of it; `503` past the call's deadline or while a dependency fails; else `200` with
/// `output` or a named `error`.
async fn port_send(State(api): State<Arc<Api>>, request: Request) -> Response {
    let (parts, bytes, call) = match api.module_call(request).await {
        Ok(admitted) => admitted,
        Err(response) => return *response,
    };
    let context = context(&parts, "");
    let parsed = ports::Call::parse(&bytes, &call);
    drop(bytes);
    let Some((tenant, sent_by)) = tenant_of(call) else {
        return module_calls::Refused::Unauthorized.into_response();
    };
    let result = async {
        let call = parsed?;
        let answer =
            tokio::time::timeout(call.deadline, ports::send(&api, &tenant, &call, sent_by))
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
/// The port `kn-notify.send`'s `statuses` ([`ports::statuses`], kn-dev spec p6/08 C14): `400` for
/// a body that is not a `port-call.v1` request of it at version 3 or later; `503` past the call's
/// deadline or while the database fails; else `200` with `output` or `Notify.Invalid`.
async fn port_statuses(State(api): State<Arc<Api>>, request: Request) -> Response {
    let (parts, bytes, call) = match api.module_call(request).await {
        Ok(admitted) => admitted,
        Err(response) => return *response,
    };
    let context = context(&parts, "");
    let parsed = ports::Call::parse_statuses(&bytes, &call);
    drop(bytes);
    let Some((tenant, _)) = tenant_of(call) else {
        return module_calls::Refused::Unauthorized.into_response();
    };
    let result = async {
        let call = parsed?;
        let answer = tokio::time::timeout(call.deadline, ports::statuses(&api, &tenant, &call))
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
/// Tests an opened `smtp-login` credential against the relay (kn-dev spec p3/05 C17, p4/07 C23):
/// the platform-scope call tests a platform credential against `notify.smtp.*`; a tenant call
/// (kn-dev spec p5/12 C11) tests the tenant's credential against its `notify.relay.port` and
/// `.tls`. The body and the relay's replies are never logged; the answer is `no-store`.
async fn credential_test(State(api): State<Arc<Api>>, request: Request) -> Response {
    let (parts, bytes, call) = match api.module_call(request).await {
        Ok(admitted) => admitted,
        Err(response) => return *response,
    };
    let context = context(&parts, "");
    let result = async {
        let request = credential_test::parse(&bytes)
            .map_err(|detail| ApiError::new(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail))?;
        drop(bytes);
        let (code, duration) = match &call.tenant {
            None => {
                let relay = api.settings.platform().relay();
                let settings = relay.settings();
                credential_test::run(&request, settings.port, settings.tls, &api.roots).await
            }
            Some(tenant) => {
                let id = TenantId::from_uuid(tenant.id).map_err(|_| unavailable())?;
                let values = api.settings.tenant(id).await.map_err(|_| unavailable())?;
                let (port, tls) = values.tenant_relay_transport();
                let route = values.tenant_route();
                credential_test::run_tenant(
                    &request,
                    port,
                    tls,
                    &route,
                    api.egress.as_deref(),
                    &api.roots,
                )
                .await
            }
        };
        Ok::<_, ApiError>(
            (
                StatusCode::OK,
                axum::Json(credential_test::answer(code, duration)),
            )
                .into_response(),
        )
    }
    .await;
    let mut response = match result {
        Ok(response) => response,
        Err(failure) => internal_error(&context, failure),
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
/// The `fcm-service-account` credential test (kn-dev spec p10/13 R40).
async fn fcm_credential_test(State(api): State<Arc<Api>>, request: Request) -> Response {
    let (parts, bytes, call) = match api.module_call(request).await {
        Ok(admitted) => admitted,
        Err(response) => return *response,
    };
    let context = context(&parts, "");
    let result = async {
        let request = credential_test::fcm::parse(&bytes)
            .map_err(|detail| ApiError::new(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail))?;
        drop(bytes);
        if call.tenant.is_some() {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "INVALID_PAYLOAD",
                "An fcm-service-account credential is platform scope",
            ));
        }
        let (url, token_url, _) = api.settings.platform().fcm();
        let client = push::fcm::Client::new(&api.roots).ok_or_else(unavailable)?;
        let (code, duration) = credential_test::fcm::run(&request, &url, &token_url, &client).await;
        Ok::<_, ApiError>(
            (
                StatusCode::OK,
                axum::Json(credential_test::answer(code, duration)),
            )
                .into_response(),
        )
    }
    .await;
    let mut response = match result {
        Ok(response) => response,
        Err(failure) => internal_error(&context, failure),
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
impl Api {
    /// `kn-notify.email` (kn-dev spec p3/10 C4–C14, p4/07 C20): one mail of a stored template,
    /// queued through the send with `source` `flow`. The idempotency key `flow:<visitId>` makes a
    /// retried visit answer its first message, uncounted; the flow cap counts flow mail only. No
    /// `SEND_EMAIL` is read: the flow's author chose the template and the recipients.
    async fn email(
        &self,
        tenant: &core_client::Tenant,
        call: &tools::Call,
        actor: Option<Uuid>,
    ) -> Result<Value, ApiError> {
        let platform = self.settings.platform();
        let input = match admission::tool(&call.parameters, platform.variable_bytes()) {
            Ok(input) => input,
            Err(refused) => return tools::refusal(refused).map(|error| error.answer()),
        };
        let typed = TenantId::from_uuid(tenant.id).map_err(|_| unavailable())?;
        let values = self
            .settings
            .tenant(typed)
            .await
            .map_err(|_| unavailable())?;
        let key = call.idempotency_key();
        let scope = store::scope(typed);
        let mut tx = self
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-notify:api"))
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
        let Prepared {
            locale,
            version,
            rendered,
            bulk,
            ..
        } = match self.render(&input.send, tenant, &values, true).await {
            Ok(rendered) => rendered,
            Err(refused) => {
                tx.rollback().await.map_err(|_| unavailable())?;
                return tools::refusal(refused).map(|error| error.answer());
            }
        };
        let suppressed = self
            .suppression(tenant.id, &input.send.recipient, bulk, &values)
            .await?;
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
                module: None,
                idempotency_key: Some(&key),
                record: record.map(|record| (record.kind.as_str(), record.id)),
                sent_by: actor,
                flow_run: Some(call.run_id),
                bulk,
                suppressed,
                headers: None,
                message_id: None,
                org_node: None,
            },
            &EventContext {
                correlation_id: Some(call.run_id.to_string()),
                user_id: actor,
                org_node: None,
            },
        )
        .await
        .map_err(|_| unavailable())?;
        self.outbox
            .commit(tx, pending.into_iter().collect())
            .await
            .map_err(|_| unavailable())?;
        metrics::transition(tools::SOURCE, metrics::status(&summary));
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

/// The split internal listener: the module protocol only ([`modules_router`]), in the shared
/// listener lifecycle and deadline. Each route verifies core's signed call first, then the
/// startup gate; health routes are merged outside and keep the process's probe semantics.
pub fn internal_listener(api: Arc<Api>, port: u16) -> kn_service::Intake {
    kn_service::Intake::new("notify internal listener", move |ctx| async move {
        let readiness = ctx.readiness.clone();
        let router = modules_router(api)
            .layer(axum::middleware::from_fn(
                move |request: Request, next: axum::middleware::Next| {
                    let readiness = readiness.clone();
                    async move {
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
