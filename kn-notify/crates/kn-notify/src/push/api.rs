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
    ApiError,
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

pub(crate) fn registration(bytes: &[u8]) -> Result<Registration, ApiError> {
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
                "The platform must be apple or android",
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
    Ok(Registration {
        platform,
        token,
        environment,
        app_id,
        locale,
    })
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
        let devices = store::devices(&mut tx, caller.user)
            .await
            .map_err(|_| unavailable())?;
        tx.commit().await.map_err(|_| unavailable())?;
        let data = devices
            .iter()
            .map(|device| device_resource(device, &context.links))
            .collect::<Result<Vec<_>, _>>()?;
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
        let input = registration(&bytes(body, caller.values.body_bytes()).await?)?;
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
        let deleted = store::unregister(&mut tx, caller.user, id)
            .await
            .map_err(|_| unavailable())?;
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
    fn a_registration_keeps_the_locale_as_sent() {
        for locale in ["en-US", "pt-BR", "zh-Hant-TW", "de"] {
            let mut attributes = good();
            attributes["locale"] = json!(locale);
            let Ok(registration) = registration(&device_body(attributes)) else {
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
