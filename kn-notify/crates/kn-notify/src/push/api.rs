//! The push routes (kn-dev spec p8/02 R52; kn-protocol `openapi/notify/push.yaml`): a signed-in
//! user's own devices, and the send of a push to one user (`SEND_PUSH`).
use super::store;
use crate::api::{Api, Caller, bytes, context, error, unavailable};
use crate::{admission, template};
use axum::{
    extract::{Path, Request, State},
    http::{HeaderValue, StatusCode, header},
    response::Response,
};
use core_api::{
    ApiError, Context,
    body::{self, Target},
};
use core_metadata::{FieldError, WriteError};
use kn_config::Secret;
use kn_jsonapi::{LinkBuilder, Source};
use kn_nats::EventContext;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use uuid::Uuid;

/// The devices collection.
pub const DEVICES: &str = "/{slug}/api/notify/push-devices";
/// One device.
pub const DEVICE: &str = "/{slug}/api/notify/push-devices/{id}";
/// The current public VAPID key for the signed-in browser app.
pub const WEB_PUSH_KEYS: &str = "/{slug}/api/notify/web-push-keys/{appId}";
/// The send.
pub const MESSAGES: &str = "/{slug}/api/notify/push-messages";
/// One push message.
pub const MESSAGE: &str = "/{slug}/api/notify/push-messages/{id}";

fn invalid(name: &str, code: &str, text: &str) -> ApiError {
    WriteError::Validation(vec![FieldError::new(name, code, text)]).into()
}
fn invalid_at(at: &str, code: &str, text: &str) -> ApiError {
    invalid("_record", code, text).with_source(Source::Pointer(at.to_owned()))
}
fn device_not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "Push device not found")
}
fn message_not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "Push message not found")
}
fn app_unknown() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "PUSH_APP_UNKNOWN",
        "The app is not one of the platform's apps",
    )
    .with_source(Source::Pointer("/data/attributes/appId".to_owned()))
}
fn disabled() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "PUSH_DISABLED",
        "Push notifications are turned off for this tenant",
    )
}

fn timestamp(micros: i64) -> Result<String, ApiError> {
    jiff::Timestamp::from_microsecond(micros)
        .map(|time| time.to_string())
        .map_err(|_| unavailable())
}

fn device_resource(device: &store::Device, links: &LinkBuilder) -> Result<Value, ApiError> {
    let id = device.id.to_string();
    Ok(json!({
        "type": "push-devices",
        "id": id,
        "attributes": {
            "platform": device.platform,
            "environment": device.environment,
            "appId": device.app_id,
            "locale": device.locale,
            "createdAt": timestamp(device.created_us)?,
            "updatedAt": timestamp(device.updated_us)?,
        },
        "links": {"self": links.path(&["notify", "push-devices", &id])},
    }))
}

fn web_device_resource(
    device: &store::WebDevice,
    app_id: &str,
    links: &LinkBuilder,
) -> Result<Value, ApiError> {
    let id = device.id.to_string();
    Ok(json!({
        "type": "push-devices",
        "id": id,
        "attributes": {
            "platform": "web", "appId": app_id, "keyVersion": device.key_version,
            "locale": device.locale, "createdAt": timestamp(device.created_us)?,
            "updatedAt": timestamp(device.updated_us)?,
        },
        "links": {"self": links.path(&["notify", "push-devices", &id])},
    }))
}

fn message_resource(message: &store::Message, links: &LinkBuilder) -> Result<Value, ApiError> {
    let id = message.id.to_string();
    let user = |id: Option<Uuid>| json!({"data": id.map(|id| json!({"type": "users", "id": id}))});
    Ok(json!({
        "type": "push-messages",
        "id": id,
        "attributes": {
            "templateKey": message.template_key,
            "locale": message.locale,
            "route": message.route,
            "params": message.params,
            "status": message.status,
            "attempts": message.attempts,
            "delivered": message.delivered,
            "lastError": message.last_error,
            "createdAt": timestamp(message.created_us)?,
            "sentAt": message.sent_us.map(timestamp).transpose()?,
        },
        "relationships": {
            "recipient": user(Some(message.recipient)),
            "sentBy": user(message.sent_by),
        },
        "links": {"self": links.path(&["notify", "push-messages", &id])},
    }))
}

/// A registration, checked against `push-device.v1`'s `$defs/create`.
pub(crate) struct Registration {
    platform: String,
    token: Secret<String>,
    environment: String,
    app_id: String,
    locale: String,
}

/// The closed browser shape. Subscription material is kept in redacted Secret wrappers.
pub(crate) struct WebRegistration {
    app_id: String,
    key_version: String,
    locale: String,
    endpoint: Secret<String>,
    p256dh: Secret<String>,
    auth: Secret<String>,
}

pub(crate) enum RegistrationInput {
    Native(Registration),
    Web(WebRegistration),
}

fn web_registration(bytes: &[u8]) -> Result<WebRegistration, ApiError> {
    let kn_service::assertion::web_enrollment::Body {
        app_id,
        key_version,
        locale,
        endpoint,
        p256dh,
        auth,
    } = kn_service::assertion::web_enrollment::parse_body(bytes).ok_or_else(|| {
        invalid(
            "_record",
            "format",
            "The browser registration must have its exact closed shape",
        )
    })?;
    if !core_vault::web_push::app_id(&app_id) {
        return Err(invalid("appId", "format", "A connected app id is required"));
    }
    if !core_vault::web_push::version(&key_version) {
        return Err(invalid(
            "keyVersion",
            "format",
            "A valid key version is required",
        ));
    }
    if !kn_service::assertion::web_enrollment::valid_locale(&locale) {
        return Err(invalid(
            "locale",
            "format",
            "The locale must be a BCP 47 tag",
        ));
    }
    if !core_vault::web_push::Subscription::valid_format(
        endpoint.expose(),
        p256dh.expose(),
        auth.expose(),
    ) {
        return Err(invalid(
            "subscription",
            "format",
            "The browser subscription is invalid",
        ));
    }
    Ok(WebRegistration {
        app_id,
        key_version,
        locale,
        endpoint,
        p256dh,
        auth,
    })
}

fn attributes(data: &mut Map<String, Value>) -> Result<Map<String, Value>, ApiError> {
    match data.remove("attributes") {
        Some(Value::Object(attributes)) => Ok(attributes),
        None => Ok(Map::new()),
        Some(_) => Err(invalid("_record", "type", "Attributes must be an object")),
    }
}

fn text(attributes: &mut Map<String, Value>, name: &str) -> Result<String, ApiError> {
    match attributes.remove(name) {
        Some(Value::String(value)) => Ok(value),
        None | Some(Value::Null) => Err(invalid(name, "required", "The attribute is required")),
        Some(_) => Err(invalid(name, "type", "The attribute must be a string")),
    }
}

/// Probe only the resource and platform discriminants using serde's duplicate-field checks.
/// Native attributes keep their existing validation, but an ambiguous resource/platform cannot
/// be reinterpreted as a native request after another web discriminant was present.
#[derive(serde::Deserialize)]
struct DeviceDiscriminant {
    data: DeviceResourceDiscriminant,
}
#[derive(serde::Deserialize)]
struct DeviceResourceDiscriminant {
    #[serde(rename = "type")]
    kind: String,
    attributes: DevicePlatformDiscriminant,
}
#[derive(serde::Deserialize)]
struct DevicePlatformDiscriminant {
    platform: String,
}

pub(crate) fn registration(bytes: &[u8]) -> Result<RegistrationInput, ApiError> {
    let mut data = body::resource_object(bytes, Target::Create("push-devices"))?;
    if let Some(name) = data
        .keys()
        .find(|name| name.as_str() != "type" && name.as_str() != "attributes")
    {
        return Err(invalid_at(
            &format!("/data/{name}"),
            "unknown",
            "Unsupported member",
        ));
    }
    let mut attributes = attributes(&mut data)?;
    let platform = text(&mut attributes, "platform")?;
    let unique = serde_json::from_slice::<DeviceDiscriminant>(bytes).is_ok_and(|document| {
        document.data.kind == "push-devices" && document.data.attributes.platform == platform
    });
    if !unique {
        return Err(invalid(
            "platform",
            "format",
            "The registration platform must be unambiguous",
        ));
    }
    if platform == "web" {
        return web_registration(bytes).map(RegistrationInput::Web);
    }
    let token = Secret::new(text(&mut attributes, "token")?);
    let environment = text(&mut attributes, "environment")?;
    let app_id = text(&mut attributes, "appId")?;
    let locale = text(&mut attributes, "locale")?;
    if let Some(name) = attributes.keys().next() {
        return Err(invalid(name, "unknown", "Unsupported attribute"));
    }
    match platform.as_str() {
        "apple" => {
            if !super::is_device_token(token.expose()) {
                return Err(invalid(
                    "token",
                    "format",
                    "The token must be 64 to 200 lower-case hex digits",
                ));
            }
            if super::apns::Environment::parse(&environment).is_none() {
                return Err(invalid(
                    "environment",
                    "enum",
                    "The environment must be production or sandbox",
                ));
            }
            if !super::is_app_id(&app_id) {
                return Err(invalid(
                    "appId",
                    "format",
                    "The app id must be <TEAMID>.<bundle id>",
                ));
            }
        }
        // R39: FCM has no sandbox, a registration token has its own grammar and an Android
        // application id is the package name.
        "android" => {
            if !super::is_fcm_token(token.expose()) {
                return Err(invalid(
                    "token",
                    "format",
                    "The token must be 20 to 4096 letters, digits, '_', ':' or '-'",
                ));
            }
            if environment != "production" {
                return Err(invalid(
                    "environment",
                    "enum",
                    "An android device registers in production",
                ));
            }
            if !super::is_android_app_id(&app_id) {
                return Err(invalid(
                    "appId",
                    "format",
                    "The app id must be an Android application id",
                ));
            }
        }
        _ => {
            return Err(invalid(
                "platform",
                "enum",
                "The platform must be apple, android or web",
            ));
        }
    }
    // The device's spelling is stored as sent (`push-device.v1`: `en-US` stays `en-US`);
    // `locale::normalize` is for comparison only, when a push picks its template variant.
    if !is_device_locale(&locale) {
        return Err(invalid(
            "locale",
            "format",
            "The locale must be a BCP 47 tag",
        ));
    }
    Ok(RegistrationInput::Native(Registration {
        platform,
        token,
        environment,
        app_id,
        locale,
    }))
}

/// `message-template.v1`'s locale: a BCP 47 tag whose language subtag is lower-case, `-` between
/// subtags. `locale::normalize` alone would also take `EN_us`, which the contract does not.
fn is_device_locale(locale: &str) -> bool {
    let language = locale.split('-').next().unwrap_or_default();
    !locale.contains('_')
        && language.bytes().all(|byte| byte.is_ascii_lowercase())
        && crate::locale::normalize(locale).is_some()
}

async fn tenant_tx<'a>(api: &'a Api, caller: &Caller) -> Result<kn_db::TenantTx<'a>, ApiError> {
    api.db
        .begin_tenant(
            &crate::store::scope(caller.tenant_id),
            kn_db::NodeBinding::root("kn-notify:push/api"),
        )
        .await
        .map_err(|_| unavailable())
}

fn key_not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "Web Push key not found")
}

fn app_allowed(caller_app: Option<&str>, app_id: &str, push_enabled: bool) -> bool {
    push_enabled && caller_app == Some(app_id) && core_vault::web_push::app_id(app_id)
}

fn public_key_document(
    properties: &core_vault::web_push::Properties,
    links: &LinkBuilder,
) -> Value {
    json!({"data": {
        "type": "web-push-keys",
        "id": properties.app_id,
        "attributes": {
            "appId": properties.app_id,
            "keyVersion": properties.key_version,
            "publicKey": properties.public_key,
        },
        "links": {"self": links.path(&["notify", "web-push-keys", &properties.app_id])},
    }})
}

/// Read just the signed caller's registered app's current VAPID public key. Disabled push,
/// a different app, an unknown app and an unavailable credential share a 404.
pub async fn web_push_key(
    State(api): State<Arc<Api>>,
    Path((slug, app_id)): Path<(String, String)>,
    request: Request,
) -> Response {
    use crate::core_client::VaultError;
    let (parts, _) = request.into_parts();
    let context = context(&parts, &slug);
    let result = async {
        let caller = api.caller_with(&parts, &slug, None).await?;
        if !app_allowed(caller.app.as_deref(), &app_id, caller.values.push_enabled()) {
            return Err(key_not_found());
        }
        let properties = api
            .core()
            .web_push_current(
                caller.tenant_id.as_uuid(),
                &app_id,
                caller.values.core_timeout(),
            )
            .await
            .map_err(|error| match error {
                VaultError::Unavailable => unavailable(),
                VaultError::Refused(_) => key_not_found(),
            })?;
        Ok::<_, ApiError>(public_key_document(&properties, &context.links))
    }
    .await;
    let mut response = match result {
        Ok(document) => context.document(StatusCode::OK, &document),
        Err(failure) => error(&context, failure),
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn browser_app(caller: &Caller) -> Option<&str> {
    // The edge verifier only accepts the capp claim with amr=app.
    caller
        .app
        .as_deref()
        .filter(|app_id| core_vault::web_push::app_id(app_id))
}

async fn browser_member(tx: &mut kn_db::TenantTx<'_>, caller: &Caller) -> Result<(), ApiError> {
    if !store::web_member(tx, caller.user)
        .await
        .map_err(|_| unavailable())?
    {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "An active member is required for browser devices",
        ));
    }
    Ok(())
}

fn web_enrollment_unavailable() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "PUSH_DISABLED",
        "Browser push enrollment is unavailable",
    )
}

/// Kn-dev spec p6/14 R12: the browser's push service is not one the platform sends through. The
/// answer names no address.
fn provider_unsupported() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "PUSH_PROVIDER_UNSUPPORTED",
        "Push is not available in this browser",
    )
    .with_source(Source::Pointer("/data/attributes/subscription".to_owned()))
}

/// Browser enrollment admission and exact forwarding. The push service must be one of the
/// process's (kn-dev spec p6/14 R12, R16); Core independently checks the original assertion, body and live policy.
async fn admit_web_registration(
    api: &Api,
    caller: &Caller,
    input: WebRegistration,
    headers: &axum::http::HeaderMap,
    bytes: axum::body::Bytes,
    context: &Context,
) -> Result<Response, ApiError> {
    if browser_app(caller) != Some(input.app_id.as_str()) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "PUSH_APP_UNKNOWN",
            "The app must match the signed connected app",
        )
        .with_source(Source::Pointer("/data/attributes/appId".to_owned())));
    }
    if !caller.values.push_enabled() {
        return Err(disabled());
    }
    let mut tx = tenant_tx(api, caller).await?;
    browser_member(&mut tx, caller).await?;
    tx.commit().await.map_err(|_| unavailable())?;
    if !caller
        .web_enrollment
        .as_ref()
        .is_some_and(|proof| proof.matches(&bytes))
    {
        return Err(ApiError::unauthorized());
    }
    let mut assertions = headers.get_all(kn_service::assertion::HEADER).iter();
    let (Some(assertion), None) = (assertions.next(), assertions.next()) else {
        return Err(ApiError::unauthorized());
    };
    let (egress, policy) = api
        .web_push
        .guard(api.settings.platform().web_push_denied_cidrs())
        .ok_or_else(unavailable)?;
    policy
        .enrollment(
            egress,
            input.endpoint.expose().clone(),
            input.p256dh.expose().clone(),
            input.auth.expose().clone(),
        )
        .await
        .map_err(|error| match error {
            core_vault::web_push::provider::Error::Unsupported => provider_unsupported(),
            // The format was checked when the body was read, so this is a listed service whose name
            // resolves to a refused address: no fault of the registration.
            core_vault::web_push::provider::Error::Destination
            | core_vault::web_push::provider::Error::Unavailable => unavailable(),
        })?;
    let receipt = api
        .core()
        .web_push_enroll(
            assertion,
            bytes,
            context.request_id.as_str(),
            caller.values.core_timeout(),
        )
        .await
        .map_err(|error| {
            use crate::core_client::EnrollmentError;
            match error {
                EnrollmentError::Unauthorized => ApiError::unauthorized(),
                EnrollmentError::Refused => crate::api::forbidden(),
                EnrollmentError::Invalid => {
                    invalid("_record", "format", "The browser registration was refused")
                }
                EnrollmentError::Unsupported => provider_unsupported(),
                EnrollmentError::Disabled => web_enrollment_unavailable(),
                EnrollmentError::Replay => ApiError::new(
                    StatusCode::CONFLICT,
                    "PUSH_ENROLLMENT_REPLAY",
                    "The browser registration must use a fresh request",
                ),
                EnrollmentError::Stale => ApiError::new(
                    StatusCode::CONFLICT,
                    "PUSH_KEY_STALE",
                    "The app's push key has changed; subscribe again with the current key",
                )
                .with_source(Source::Pointer("/data/attributes/keyVersion".to_owned())),
                EnrollmentError::Limit => ApiError::new(
                    StatusCode::CONFLICT,
                    "PUSH_DEVICE_LIMIT",
                    "The user has the most devices allowed",
                ),
                EnrollmentError::Unavailable => unavailable(),
            }
        })?;
    if receipt.key_version != input.key_version || receipt.locale != input.locale {
        return Err(unavailable());
    }
    let device = store::WebDevice {
        id: receipt.id,
        key_version: receipt.key_version,
        locale: receipt.locale,
        created_us: receipt.created_us,
        updated_us: receipt.updated_us,
    };
    let resource = web_device_resource(&device, &input.app_id, &context.links)?;
    let mut response = context.document(
        if receipt.created {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        &json!({"data":resource}),
    );
    if receipt.created {
        let location = context
            .links
            .path(&["notify", "push-devices", &device.id.to_string()]);
        response.headers_mut().insert(
            header::LOCATION,
            HeaderValue::from_str(&location).map_err(|_| unavailable())?,
        );
    }
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

/// `GET /{slug}/api/notify/push-devices`: the caller's own devices.
pub async fn list_devices(
    State(api): State<Arc<Api>>,
    Path(slug): Path<String>,
    request: Request,
) -> Response {
    let (parts, _) = request.into_parts();
    let context = context(&parts, &slug);
    let result = async {
        let caller = api.caller_with(&parts, &slug, None).await?;
        let mut tx = tenant_tx(&api, &caller).await?;
        let native = store::devices(&mut tx, caller.user)
            .await
            .map_err(|_| unavailable())?;
        let mut entries = native
            .iter()
            .map(|device| {
                Ok((
                    device.created_us,
                    device.id,
                    device_resource(device, &context.links)?,
                ))
            })
            .collect::<Result<Vec<_>, ApiError>>()?;
        if let Some(app_id) = browser_app(&caller) {
            browser_member(&mut tx, &caller).await?;
            let web = store::web_devices(&mut tx, caller.user, app_id)
                .await
                .map_err(|_| unavailable())?;
            for device in &web {
                entries.push((
                    device.created_us,
                    device.id,
                    web_device_resource(device, app_id, &context.links)?,
                ));
            }
        }
        tx.commit().await.map_err(|_| unavailable())?;
        entries.sort_by_key(|(created, id, _)| (*created, *id));
        let data: Vec<_> = entries
            .into_iter()
            .map(|(_, _, resource)| resource)
            .collect();
        Ok::<_, ApiError>(json!({
            "data": data,
            "links": {"self": context.links.path(&["notify", "push-devices"])},
        }))
    }
    .await;
    match result {
        Ok(document) => context.document(StatusCode::OK, &document),
        Err(failure) => error(&context, failure),
    }
}

/// `POST /{slug}/api/notify/push-devices`: `201` new, `200` a known token now the caller's.
pub async fn register_device(
    State(api): State<Arc<Api>>,
    Path(slug): Path<String>,
    request: Request,
) -> Response {
    let (parts, body) = request.into_parts();
    let context = context(&parts, &slug);
    let result = async {
        let caller = api.caller_with(&parts, &slug, None).await?;
        let raw_body = bytes(body, caller.values.body_bytes()).await?;
        if caller
            .web_enrollment
            .as_ref()
            .is_some_and(|proof| !proof.matches(&raw_body))
        {
            return Err(ApiError::unauthorized());
        }
        let input = match registration(&raw_body)? {
            RegistrationInput::Native(input) if caller.web_enrollment.is_none() => input,
            RegistrationInput::Native(_) => return Err(ApiError::unauthorized()),
            RegistrationInput::Web(input) => {
                return admit_web_registration(
                    &api,
                    &caller,
                    input,
                    &parts.headers,
                    raw_body,
                    &context,
                )
                .await;
            }
        };
        // Kn-dev spec p10/15 R30 b: the platform's list or the workspace's own.
        let known = caller.values.registration_app_ids(&input.platform);
        if !known.iter().any(|id| id == &input.app_id) {
            return Err(app_unknown());
        }
        let mut tx = tenant_tx(&api, &caller).await?;
        let registered = store::register(
            &mut tx,
            store::Registration {
                user: caller.user,
                platform: &input.platform,
                token: &input.token,
                environment: &input.environment,
                app_id: &input.app_id,
                locale: &input.locale,
            },
        )
        .await
        .map_err(|_| unavailable())?;
        let store::Registered::Device { device, created } = registered else {
            tx.rollback().await.map_err(|_| unavailable())?;
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "PUSH_DEVICE_LIMIT",
                "The user has the most devices allowed",
            ));
        };
        tx.commit().await.map_err(|_| unavailable())?;
        let resource = device_resource(&device, &context.links)?;
        let status = if created {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        };
        let mut response = context.document(status, &json!({"data": resource}));
        if created {
            let location = context
                .links
                .path(&["notify", "push-devices", &device.id.to_string()]);
            response.headers_mut().insert(
                header::LOCATION,
                HeaderValue::from_str(&location).map_err(|_| unavailable())?,
            );
        }
        Ok::<_, ApiError>(response)
    }
    .await;
    match result {
        Ok(response) => response,
        Err(failure) => error(&context, failure),
    }
}

/// `DELETE /{slug}/api/notify/push-devices/{id}`: `204`; another user's or unknown is `404`.
pub async fn delete_device(
    State(api): State<Arc<Api>>,
    Path((slug, id)): Path<(String, String)>,
    request: Request,
) -> Response {
    let (parts, _) = request.into_parts();
    let context = context(&parts, &slug);
    let result = async {
        let caller = api.caller_with(&parts, &slug, None).await?;
        let id = Uuid::parse_str(&id).map_err(|_| device_not_found())?;
        let mut tx = tenant_tx(&api, &caller).await?;
        let app = browser_app(&caller);
        if app.is_some() {
            browser_member(&mut tx, &caller).await?;
        }
        let deleted = store::unregister(&mut tx, caller.user, id)
            .await
            .map_err(|_| unavailable())?;
        let deleted = if !deleted && let Some(app_id) = app {
            store::unregister_web(&mut tx, caller.user, app_id, id)
                .await
                .map_err(|_| unavailable())?
        } else {
            deleted
        };
        tx.commit().await.map_err(|_| unavailable())?;
        if deleted {
            Ok(())
        } else {
            Err(device_not_found())
        }
    }
    .await;
    match result {
        Ok(()) => context.no_content(),
        Err(failure) => error(&context, failure),
    }
}

/// A send, checked against `push-message.v1`'s `$defs/create`.
pub(crate) struct Send {
    template_key: String,
    locale: Option<String>,
    variables: Secret<Value>,
    route: String,
    params: Value,
    recipient: Uuid,
}

pub(crate) fn send_input(bytes: &[u8], variable_bytes: usize) -> Result<Send, ApiError> {
    let mut data = body::resource_object(bytes, Target::Create("push-messages"))?;
    let mut attributes = attributes(&mut data)?;
    let relationships = data.remove("relationships");
    if let Some(name) = data.keys().find(|name| name.as_str() != "type") {
        return Err(invalid_at(
            &format!("/data/{name}"),
            "unknown",
            "Unsupported member",
        ));
    }
    let template_key = text(&mut attributes, "templateKey")?;
    if !admission::key(&template_key) {
        return Err(invalid(
            "templateKey",
            "format",
            "The template key is not valid",
        ));
    }
    let locale = match attributes.remove("locale") {
        None | Some(Value::Null) => None,
        Some(Value::String(locale)) => Some(
            crate::locale::normalize(&locale)
                .ok_or_else(|| invalid("locale", "format", "The locale must be a BCP 47 tag"))?,
        ),
        Some(_) => return Err(invalid("locale", "type", "The locale must be a string")),
    };
    let variables = match attributes.remove("variables") {
        None => Value::Object(Map::new()),
        Some(Value::Object(variables)) => Value::Object(variables),
        Some(_) => return Err(invalid("variables", "type", "Variables must be an object")),
    };
    if serde_json::to_vec(&variables).map_or(usize::MAX, |bytes| bytes.len()) > variable_bytes {
        return Err(invalid("variables", "size", "Variables are too large"));
    }
    let route = text(&mut attributes, "route")?;
    if !super::is_route(&route) {
        return Err(invalid(
            "route",
            "format",
            "The route must be a ui-routes key",
        ));
    }
    let params = attributes.remove("params").unwrap_or_else(|| json!({}));
    if !super::is_params(&params) {
        return Err(invalid(
            "params",
            "format",
            "Params are at most 20 named strings of at most 200 characters",
        ));
    }
    if let Some(name) = attributes.keys().next() {
        return Err(invalid(name, "unknown", "Unsupported attribute"));
    }
    let at = "/data/relationships/recipient";
    let recipient = relationships
        .as_ref()
        .and_then(|value| value.get("recipient"))
        .and_then(|value| value.get("data"))
        .ok_or_else(|| invalid_at(at, "required", "The recipient is required"))?;
    if recipient.get("type").and_then(Value::as_str) != Some("users") {
        return Err(invalid_at(
            at,
            "type",
            "The recipient must be a users identifier",
        ));
    }
    let recipient = recipient
        .get("id")
        .and_then(Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(|| invalid_at(at, "format", "The recipient id must be a UUID"))?;
    if let Some(name) = relationships
        .as_ref()
        .and_then(Value::as_object)
        .and_then(|object| object.keys().find(|name| name.as_str() != "recipient"))
    {
        return Err(invalid_at(
            &format!("/data/relationships/{name}"),
            "unknown",
            "Unsupported relationship",
        ));
    }
    Ok(Send {
        template_key,
        locale,
        variables: Secret::new(variables),
        route,
        params,
        recipient,
    })
}

/// `POST /{slug}/api/notify/push-messages` (`SEND_PUSH`).
pub async fn send(
    State(api): State<Arc<Api>>,
    Path(slug): Path<String>,
    request: Request,
) -> Response {
    let (parts, body) = request.into_parts();
    let context = context(&parts, &slug);
    let result = async {
        let caller = api
            .caller_with(&parts, &slug, Some(super::SEND_PUSH))
            .await?;
        let input = send_input(
            &bytes(body, caller.values.body_bytes()).await?,
            caller.values.variable_bytes(),
        )?;
        if !caller.values.push_enabled() {
            return Err(disabled());
        }
        let recipient = api
            .core()
            .principal(
                caller.tenant.id,
                input.recipient,
                None,
                caller.values.core_timeout(),
            )
            .await
            .map_err(|_| unavailable())?;
        if recipient.is_none_or(|principal| principal.status != "ACTIVE") {
            return Err(invalid_at(
                "/data/relationships/recipient",
                "inactive",
                "The recipient must be an active user of the tenant",
            ));
        }
        let mut tx = tenant_tx(&api, &caller).await?;
        let locale = match input.locale.clone() {
            Some(locale) => Some(locale),
            None => store::device_locale(&mut tx, input.recipient)
                .await
                .map_err(|_| unavailable())?,
        };
        let crate::api::Prepared {
            locale,
            version,
            rendered,
            ..
        } = api
            .render(
                &admission::Send {
                    // A push has no address: `recipient` renders empty.
                    recipient: Secret::new(String::new()),
                    key: input.template_key.clone(),
                    locale,
                    variables: Secret::new(input.variables.expose().clone()),
                    record: None,
                    // Push renders at the root (kn-dev spec p9/08 brands mail only).
                    org_node: None,
                },
                &caller.tenant,
                &caller.values,
                false,
            )
            .await?;
        let template::Rendered { subject, text, .. } = rendered;
        // The body is the text part; a variant without one sends its subject twice.
        let body = text.unwrap_or_else(|| Secret::new(subject.expose().clone()));
        let id = Uuid::now_v7();
        let pending = store::enqueue(
            &mut tx,
            &api.outbox,
            store::New {
                id,
                recipient: input.recipient,
                sent_by: caller.user,
                template_key: &input.template_key,
                locale: &locale,
                version,
                title: &subject,
                body: &body,
                route: &input.route,
                params: &input.params,
                // `push-messages` sends the email parts, which name no web path.
                web_path: "/",
            },
            &EventContext {
                correlation_id: Some(context.request_id.as_str().to_owned()),
                user_id: Some(caller.user),
                org_node: Some(caller.node),
            },
        )
        .await
        .map_err(|_| unavailable())?;
        let message = store::message(&mut tx, id)
            .await
            .map_err(|_| unavailable())?
            .ok_or_else(unavailable)?;
        api.outbox
            .commit(tx, vec![pending])
            .await
            .map_err(|_| unavailable())?;
        let resource = message_resource(&message, &context.links)?;
        let mut response = context.document(StatusCode::CREATED, &json!({"data": resource}));
        let location = context
            .links
            .path(&["notify", "push-messages", &id.to_string()]);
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

/// `GET /{slug}/api/notify/push-messages/{id}` (`SEND_PUSH`).
pub async fn get_message(
    State(api): State<Arc<Api>>,
    Path((slug, id)): Path<(String, String)>,
    request: Request,
) -> Response {
    let (parts, _) = request.into_parts();
    let context = context(&parts, &slug);
    let result = async {
        let caller = api
            .caller_with(&parts, &slug, Some(super::SEND_PUSH))
            .await?;
        let id = Uuid::parse_str(&id).map_err(|_| message_not_found())?;
        let mut tx = tenant_tx(&api, &caller).await?;
        let message = store::message(&mut tx, id)
            .await
            .map_err(|_| unavailable())?
            .ok_or_else(message_not_found)?;
        tx.commit().await.map_err(|_| unavailable())?;
        Ok::<_, ApiError>(json!({"data": message_resource(&message, &context.links)?}))
    }
    .await;
    match result {
        Ok(document) => context.document(StatusCode::OK, &document),
        Err(failure) => error(&context, failure),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_push_key_document_is_app_bound_and_public_only() {
        use core_vault::web_push::{KeyState, Properties};
        const APP: &str = "kca_00000000000000000000000001";
        assert!(app_allowed(Some(APP), APP, true));
        assert!(!app_allowed(None, APP, true));
        assert!(!app_allowed(
            Some("kca_00000000000000000000000002"),
            APP,
            true
        ));
        assert!(!app_allowed(Some(APP), APP, false));
        let properties = Properties {
            app_id: APP.into(),
            origin: "https://app.example.test".into(),
            key_version: "v1".into(),
            public_key: "public-point".into(),
            contact: "mailto:push@example.test".into(),
            state: KeyState::Current,
        };
        let document = public_key_document(&properties, &LinkBuilder::new("sample"));
        assert_eq!(
            document["data"]["attributes"],
            json!({"appId":APP,"keyVersion":"v1","publicKey":"public-point"})
        );
        assert!(!document.to_string().contains("example.test"));
    }

    fn device_body(attributes: Value) -> Vec<u8> {
        json!({"data": {"type": "push-devices", "attributes": attributes}})
            .to_string()
            .into_bytes()
    }
    fn good() -> Value {
        json!({
            "platform": "apple",
            "token": "ab".repeat(32),
            "environment": "sandbox",
            "appId": "ABCDE12345.io.example.app",
            "locale": "en-US",
        })
    }
    fn pointer(error: &ApiError) -> String {
        error.errors()[0]["source"]["pointer"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }

    #[test]
    fn browser_registration_is_closed_and_validates_material() {
        let sample = json!({"platform":"web","appId":"kca_00000000000000000000000001","keyVersion":"v1","locale":"en-US","subscription":{"endpoint":"https://push.example.test/token","p256dh":"BGsX0fLhLEJH-Lzm5WOkQPJ3A32BLeszoPShOUXYmMKWT-NC4v4af5uO5-tKfA-eFivOM1drMV7Oy7ZAaDe_UfU","auth":"AAAAAAAAAAAAAAAAAAAAAA"}});
        assert!(matches!(
            registration(&device_body(sample.clone())),
            Ok(RegistrationInput::Web(_))
        ));
        for (field, bad) in [
            ("token", json!("secret")),
            ("environment", json!("production")),
            ("appId", json!("not-app")),
            ("keyVersion", json!("space value")),
            ("locale", json!("en_US")),
        ] {
            let mut attributes = sample.clone();
            attributes[field] = bad;
            assert!(registration(&device_body(attributes)).is_err(), "{field}");
        }
        for (field, bad) in [
            ("endpoint", json!("https://user@push.example.test/token")),
            ("endpoint", json!("https://127.0.0.1/token")),
            ("endpoint", json!("https://push.example.test:444/token")),
            ("p256dh", json!("bad")),
            ("auth", json!("bad")),
            ("extra", json!(true)),
        ] {
            let mut attributes = sample.clone();
            attributes["subscription"][field] = bad;
            assert!(registration(&device_body(attributes)).is_err(), "{field}");
        }
    }

    #[test]
    fn conflicting_browser_and_native_discriminants_can_never_register() {
        let native = String::from_utf8_lossy(&device_body(good())).into_owned();
        let duplicate = native.replace(
            "\"platform\":\"apple\"",
            "\"platform\":\"web\",\"platform\":\"apple\"",
        );
        assert_ne!(native, duplicate);
        assert!(registration(duplicate.as_bytes()).is_err());
        let reverse = native.replace(
            "\"platform\":\"apple\"",
            "\"platform\":\"apple\",\"platform\":\"web\"",
        );
        assert!(registration(reverse.as_bytes()).is_err());
    }

    #[test]
    fn a_registration_keeps_the_locale_as_sent() {
        for locale in ["en-US", "pt-BR", "zh-Hant-TW", "de"] {
            let mut attributes = good();
            attributes["locale"] = json!(locale);
            let Ok(RegistrationInput::Native(registration)) =
                registration(&device_body(attributes))
            else {
                unreachable!("{locale} must be accepted")
            };
            assert_eq!(registration.locale, locale);
        }
    }

    #[test]
    fn a_registration_is_checked_at_its_pointers() {
        assert!(registration(&device_body(good())).is_ok());
        for (name, value) in [
            ("platform", json!("windows")),
            ("token", json!("XYZ")),
            ("environment", json!("staging")),
            ("appId", json!("io.example.app")),
            ("locale", json!("not a locale")),
        ] {
            let mut attributes = good();
            attributes[name] = value;
            let Err(error) = registration(&device_body(attributes)) else {
                unreachable!("{name} must be refused")
            };
            assert_eq!(error.status(), StatusCode::BAD_REQUEST, "{name}");
            assert_eq!(pointer(&error), format!("/data/attributes/{name}"));
        }
        for locale in ["EN-us", "en_US"] {
            let mut attributes = good();
            attributes["locale"] = json!(locale);
            assert!(registration(&device_body(attributes)).is_err(), "{locale}");
        }
        let mut extra = good();
        extra["userId"] = json!("x");
        assert!(registration(&device_body(extra)).is_err());
        let with_id = json!({"data": {"type": "push-devices", "id": "x", "attributes": good()}});
        let Err(error) = registration(with_id.to_string().as_bytes()) else {
            unreachable!()
        };
        assert_eq!(error.status(), StatusCode::FORBIDDEN);
    }

    #[test]
    fn a_send_names_its_recipient_as_a_relationship() {
        let body = |relationships: Value| {
            json!({"data": {"type": "push-messages", "attributes": {"templateKey": "case.opened", "route": "records.detail", "params": {"id": "1"}}, "relationships": relationships}})
                .to_string()
                .into_bytes()
        };
        let id = Uuid::now_v7();
        let input = send_input(
            &body(json!({"recipient": {"data": {"type": "users", "id": id}}})),
            65_536,
        )
        .unwrap_or_else(|_| unreachable!());
        assert_eq!(input.recipient, id);
        assert_eq!(input.route, "records.detail");
        let Err(error) = send_input(&body(json!({})), 65_536) else {
            unreachable!()
        };
        assert_eq!(pointer(&error), "/data/relationships/recipient");
    }
}
