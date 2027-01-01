//! Fresh, authenticated Core reads with bounded streaming decode. No response body enters errors.
use std::time::Duration;

use futures::StreamExt as _;
use kn_config::Secret;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;
use url::Url;
use uuid::Uuid;

/// Contract ceiling for three JSON-escaped source variants, before decoding.
pub const TEMPLATE_RESPONSE_MAX: usize = 24 * 1024 * 1024;
const IDENTITY_RESPONSE_MAX: usize = 1024 * 1024;
/// Ceiling of a vault capability answer or refusal (an `smtp-login` answer is under 2 KiB).
const VAULT_RESPONSE_MAX: usize = 64 * 1024;
/// Core's `notify.smtp` read capability (kn-protocol `openapi/internal/vault.yaml`).
pub const SMTP_CAPABILITY: &str = "notify.smtp";
/// Core's `notify.relay` read capability: a tenant's own relay login (kn-dev spec p5/12 C7).
pub const RELAY_CAPABILITY: &str = "notify.relay";
/// Core's capability for an APNs key (kn-dev spec p8/02 R52).
pub const APNS_CAPABILITY: &str = "notify.apns";
/// The vault capability that reads an `fcm-service-account` credential (kn-dev spec p10/13 R40).
pub const FCM_CAPABILITY: &str = "notify.fcm";
/// Core's capability that opens one browser for one send (kn-dev spec p6/14 R13).
pub const WEB_PUSH_DELIVERY_CAPABILITY: &str = "notify.web-push-delivery";

/// Sanitized response from the dedicated enrollment owner. No private request/response data is
/// retained in an error, and an unrecognized old/new-Core response fails closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EnrollmentError {
    Unauthorized,
    Refused,
    Invalid,
    Unsupported,
    Disabled,
    Stale,
    Replay,
    Limit,
    Unavailable,
}

/// The complete browser-safe metadata returned by the protected registry owner.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct EnrollmentReceipt {
    pub id: Uuid,
    pub key_version: String,
    pub locale: String,
    pub created_us: i64,
    pub updated_us: i64,
    pub created: bool,
}

/// The enrollment one browser send names (kn-dev spec p6/14 R13).
pub(crate) struct WebDevice<'a> {
    pub tenant: Uuid,
    pub member: Uuid,
    pub device: Uuid,
    pub revision: Uuid,
    pub app_id: &'a str,
}

/// One opened browser, for one send. No `Debug`: it holds the subscription and the private key.
pub(crate) struct WebDelivery {
    pub subscription: core_vault::web_push::Subscription,
    pub key: core_vault::web_push::Properties,
    pub private_key: Secret<String>,
}

/// The `notify.web-push-delivery` answer.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WebDeliveryAnswer {
    #[serde(rename = "credential")]
    _credential: String,
    credential_type: String,
    properties: Value,
    secret: WebDeliverySecret,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WebDeliverySecret {
    #[serde(deserialize_with = "secret")]
    private_key: Secret<String>,
    subscription: WebSubscription,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WebSubscription {
    #[serde(deserialize_with = "secret")]
    endpoint: Secret<String>,
    #[serde(deserialize_with = "secret")]
    p256dh: Secret<String>,
    #[serde(deserialize_with = "secret")]
    auth: Secret<String>,
}
/// Whom a report schedule stops for (kn-dev spec p11/06 R19).
pub enum StopFor<'a> {
    /// A user of the tenant.
    User(Uuid),
    /// An address of nobody in the tenant.
    Address(&'a Secret<String>),
}

/// Why core gave no file for a mail (kn-dev spec p11/05 R22).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileError {
    /// It is not there, or not this person's to have any more: no attempt will find it.
    Gone,
    /// It has more bytes than the mail may carry.
    TooLarge,
    /// Core did not answer as it should; another attempt may.
    Unavailable,
}

/// Why the vault did not hand over the relay credential. Holds no body, name or value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VaultError {
    /// Timeout, transport, `5xx`, another status or a malformed answer: retried with backoff.
    Unavailable,
    /// Core's `422` refusal: permanent.
    Refused(Refusal),
}

/// A refusal code of `schemas/internal/vault-capability-read.v1.schema.json#/$defs/refusal`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// `CREDENTIAL_UNAVAILABLE`, also for an unknown code or an answer of another type.
    Unavailable,
    /// `CREDENTIAL_NEEDS_TLS`.
    NeedsTls,
    /// `CREDENTIAL_BINDING_MISMATCH`.
    BindingMismatch,
}
impl Refusal {
    fn of(code: &str) -> Self {
        match code {
            "CREDENTIAL_NEEDS_TLS" => Self::NeedsTls,
            "CREDENTIAL_BINDING_MISMATCH" => Self::BindingMismatch,
            _ => Self::Unavailable,
        }
    }
    /// The permanent delivery failure with this refusal's code.
    pub fn failure(self) -> crate::delivery::Failure {
        match self {
            Self::Unavailable => crate::delivery::Failure::CredentialUnavailable,
            Self::NeedsTls => crate::delivery::Failure::CredentialNeedsTls,
            Self::BindingMismatch => crate::delivery::Failure::CredentialBindingMismatch,
        }
    }
}

/// The capability answer. The password deserializes straight into a [`Secret`]; no Debug.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CapabilityAnswer {
    #[serde(rename = "credential")]
    _credential: String,
    credential_type: String,
    properties: LoginProperties,
    secret: LoginSecret,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LoginProperties {
    host: String,
    username: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LoginSecret {
    #[serde(deserialize_with = "secret")]
    password: Secret<String>,
}
fn secret<'de, D: serde::Deserializer<'de>>(value: D) -> Result<Secret<String>, D::Error> {
    String::deserialize(value).map(Secret::new)
}
/// The `notify.apns` answer (kn-dev spec p8/02 R52). The key deserializes into a [`Secret`].
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ApnsAnswer {
    #[serde(rename = "credential")]
    _credential: String,
    credential_type: String,
    properties: ApnsProperties,
    secret: ApnsSecret,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ApnsProperties {
    app_id: String,
    team_id: String,
    key_id: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ApnsSecret {
    #[serde(deserialize_with = "secret")]
    auth_key: Secret<String>,
}
/// The `notify.fcm` answer (kn-dev spec p10/13 R40): the private key is a [`Secret`].
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FcmAnswer {
    #[serde(rename = "credential")]
    _credential: String,
    credential_type: String,
    properties: FcmProperties,
    secret: FcmSecret,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FcmProperties {
    app_id: String,
    project_id: String,
    client_email: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FcmSecret {
    #[serde(deserialize_with = "secret")]
    private_key: Secret<String>,
}
#[derive(Deserialize)]
struct Refused {
    errors: Vec<RefusedError>,
}
#[derive(Deserialize)]
struct RefusedError {
    code: String,
}

/// One call of a connector operation (kn-dev spec p10/13 R6). No Debug: the input is the
/// recipient's data.
pub struct ConnectorCall<'a> {
    /// The connector key.
    pub connector: &'a str,
    /// The operation key.
    pub operation: &'a str,
    /// The operation's input, the provider's `mapping` rendered.
    pub input: &'a serde_json::Value,
    /// The delivery id (R55).
    pub idempotency_key: &'a str,
}

/// What core answered: the outcome's status and error name only (no output, no cause text).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectorAnswer {
    /// A `200`: the outcome's `status` and its error's `name`.
    Done {
        /// `SUCCEEDED`, `PENDING`, `FAILED`, `UNKNOWN`, ....
        status: String,
        /// The error's name, when there is one.
        error: Option<String>,
    },
    /// Any other HTTP status.
    Refused(u16),
}

/// Categorized upstream refusal without token, URL, response content, or transport details.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// Bootstrap base URL/client configuration was invalid.
    #[error("Invalid Core client configuration")]
    Configuration,
    /// The lookup arguments do not match the bounded contract.
    #[error("Invalid Core lookup arguments")]
    Arguments,
    /// The call exceeded the configured wall-clock timeout.
    #[error("Core call timed out")]
    Timeout,
    /// DNS, TLS, connection, or streamed body failed.
    #[error("Core transport unavailable")]
    Transport,
    /// Core returned a non-success status other than the defined not-found result.
    #[error("Core call refused")]
    Status,
    /// The streamed body exceeded the contract limit.
    #[error("Core response exceeds byte limit")]
    TooLarge,
    /// The bounded response did not match its expected shape.
    #[error("Core response is invalid")]
    Response,
}

/// Fresh tenant context. No local tenant-table lookup is permitted.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tenant {
    /// Tenant identity.
    pub id: Uuid,
    /// Committed routing slug.
    pub slug: String,
    /// Committed display name.
    pub name: String,
    /// Only ACTIVE tenants may enqueue mail.
    pub status: String,
}

/// Fresh user authorization used by the public API.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Principal {
    /// User identity, checked against the assertion.
    pub user_id: Uuid,
    /// Tenant identity, checked against the request.
    pub tenant_id: Uuid,
    /// Current user status.
    pub status: String,
    /// Current system permissions.
    pub system_permissions: Vec<String>,
}

/// `GET /internal/principals/{tenantId}/{userId}?via=<act.sub>` (kn-dev spec p8/06 R5(a)): the
/// two-sided meet of the caller and the install whose service principal is `via`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ViaPrincipal {
    /// The meet: `systemPermissions` are those both sides hold.
    #[serde(flatten)]
    pub principal: Principal,
    /// The read-only meet: each passes a read only, never a write.
    #[serde(default)]
    pub read_only_system_permissions: Vec<String>,
    /// The install's service principal the answer was computed through.
    pub via: Uuid,
}

/// Core's answer to an operation-plan reservation (kn-dev spec p8/06 R12).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reserved {
    /// `204`: the plan is `reserved` for this request.
    Reserved,
    /// `409 PLAN_MISMATCH` with core's `meta.reason`.
    Mismatch(String),
}

/// The reasons a `PLAN_MISMATCH` names (kn-protocol `errors.yaml`).
pub const MISMATCH_REASONS: [&str; 5] = ["state", "session", "actor", "operation", "digest"];
/// At most this many error codes go with an outcome (`operation-plan.v1` `$defs/outcome`).
pub const MAX_OUTCOME_CODES: usize = 20;
/// The longest error code an outcome carries.
pub const MAX_OUTCOME_CODE_CHARS: usize = 64;
/// The cap of a reservation's or outcome's answer.
const PLAN_RESPONSE_MAX: usize = 16 * 1024;

/// The `reason` of a `409 PLAN_MISMATCH` document, if it names one of [`MISMATCH_REASONS`].
pub fn mismatch_reason(bytes: &[u8]) -> Option<String> {
    let document: Value = serde_json::from_slice(bytes).ok()?;
    let error = document.get("errors")?.as_array()?.first()?;
    if error.get("code")?.as_str()? != "PLAN_MISMATCH" {
        return None;
    }
    let reason = error.get("meta")?.get("reason")?.as_str()?;
    MISMATCH_REASONS
        .contains(&reason)
        .then(|| reason.to_owned())
}

/// A template source variant. Deliberately has no Debug/Serialize implementation.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Variant {
    /// Authored locale spelling.
    pub locale: String,
    /// Subject source, revalidated by Core against immutable secret classifications.
    pub subject: String,
    /// HTML source.
    pub html: String,
    /// Optional plain-text source.
    pub text: Option<String>,
    /// Variable schema.
    pub variables: Value,
    /// History version captured by the send.
    pub version: i64,
    /// Whether the recipient may not decline this mail (kn-dev spec p5/13 C2): `false` is bulk
    /// mail, which carries the unsubscribe headers and an unsubscribe stops. Absent from a core
    /// older than spec p5/13: `true`, as every template was.
    #[serde(default = "transactional")]
    pub transactional: bool,
    /// The per-channel template parts (kn-dev spec p10/13 R9): an object from a channel key other
    /// than `email` to that channel's part sources. Absent from a core older than p10/13.
    #[serde(default)]
    pub channels: Option<Value>,
    /// The template's explicit category (R13); `None` derives it from `transactional`
    /// ([`crate::channels::category_of`]).
    #[serde(default)]
    pub category: Option<String>,
}
fn transactional() -> bool {
    true
}
/// The tenant's brand as core sends it (kn-dev spec p5/02 C17); the caller re-checks both
/// values (`template::Brand::checked`) before they reach the render context.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Brand {
    /// The active theme's light logo, or `None`.
    pub logo_url: Option<String>,
    /// The active theme's light primary color, or `None`.
    pub primary_color: Option<String>,
    /// The effective `ui.brand.name` at the read's node (kn-dev spec p9/08 R18), or `None`;
    /// absent from a core older than p9/08.
    #[serde(default)]
    pub name: Option<String>,
}

/// Core's answer to a template read: the requested variants and the tenant's brand.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Templates {
    key: String,
    /// The 1–3 requested locale candidates core found.
    pub variants: Vec<Variant>,
    /// Absent from a core older than kn-dev spec p5/02: both values `None`.
    #[serde(default)]
    pub brand: Brand,
}

/// The key the worker reads at a message's node (kn-dev spec p9/08 R20).
const FROM_NAME: &str = "notify.from.name";
const RELAY_FROM_ADDRESS: &str = "notify.relay.from-address";
/// The largest effective-settings answer read (20 keys at most; kn-notify asks for one).
const EFFECTIVE_RESPONSE_MAX: usize = 64 * 1024;

/// Core's effective values at a node (kn-protocol `effective-settings.v1`, kn-dev spec p9/08 R21).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Effective {
    tenant_id: Uuid,
    /// The node the answer used; `None` for the root (an unknown node is answered there).
    org_node_id: Option<Uuid>,
    settings: std::collections::HashMap<String, EffectiveValue>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EffectiveValue {
    value: Value,
    #[allow(dead_code)]
    source: Value,
}

struct SchemaBytes(usize);
impl std::io::Write for SchemaBytes {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > (256 * 1024_usize).saturating_sub(self.0) {
            return Err(std::io::Error::other("schema byte limit"));
        }
        self.0 += bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The collection of core's package that holds the tenant's suppressed addresses (kn-dev spec
/// p5/13 C1), opened to this module by its `nativeWrite` attribute.
pub const SUPPRESSIONS: &str = "email-suppressions";
const RECORDS_RESPONSE_MAX: usize = 64 * 1024;

/// Why an address gets no mail (kn-dev spec p5/13 C1, C3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// A recipient's unsubscribe: bulk mail only.
    Unsubscribe,
    /// A permanent bounce: all mail.
    Bounce,
    /// A spam complaint: bulk mail only.
    Complaint,
    /// An admin's entry: bulk mail only.
    Manual,
}
impl Reason {
    /// The stored value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unsubscribe => "UNSUBSCRIBE",
            Self::Bounce => "BOUNCE",
            Self::Complaint => "COMPLAINT",
            Self::Manual => "MANUAL",
        }
    }
    fn of(value: &str) -> Option<Self> {
        Some(match value {
            "UNSUBSCRIBE" => Self::Unsubscribe,
            "BOUNCE" => Self::Bounce,
            "COMPLAINT" => Self::Complaint,
            "MANUAL" => Self::Manual,
            _ => return None,
        })
    }
    /// Whether this reason stops a message that is (`bulk`) or is not bulk mail (C3).
    pub fn stops(self, bulk: bool) -> bool {
        bulk || self == Self::Bounce
    }
}

/// The outcome of an upsert of a suppression (C5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Outcome {
    /// No entry matched: one was created.
    Created,
    /// An entry with the same or a wider-scoped reason was there.
    Unchanged,
    /// An entry of a narrower reason became `BOUNCE`.
    Widened,
}

/// A suppression to add (C5). `message`, `feedback_id` and `detail` are the system-maintained
/// fields; none holds an address.
pub struct Suppression<'a> {
    /// The address, lower-cased by the caller.
    pub address: &'a str,
    /// Its reason.
    pub reason: Reason,
    /// The message an unsubscribe came from.
    pub message: Option<Uuid>,
    /// SES's `feedbackId`.
    pub feedback_id: Option<&'a str>,
    /// The bounce subtype or complaint type.
    pub detail: Option<&'a str>,
}

#[derive(Deserialize)]
struct Records {
    records: Vec<RecordReason>,
}
#[derive(Deserialize)]
struct RecordReason {
    reason: String,
}
#[derive(Deserialize)]
struct Upserted {
    #[serde(rename = "id")]
    _id: Uuid,
    outcome: Outcome,
}

/// A reusable transport; every method performs a fresh Core request, with no result cache.
#[derive(Clone)]
pub struct Client {
    base: Url,
    token: Secret<String>,
    http: reqwest::Client,
    /// `KN_NOTIFY_MODULE_CALL_JWKS_URL` (kn-dev spec p4/15 C6), else core's internal route.
    module_call_jwks: Option<Url>,
}
impl Client {
    /// Builds a redirect-refusing client. The caller supplies the live per-call deadline.
    pub fn new(base: Url, token: Secret<String>) -> Result<Self, Error> {
        if !matches!(base.scheme(), "http" | "https")
            || base.host_str().is_none()
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
        {
            return Err(Error::Configuration);
        }
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| Error::Configuration)?;
        Ok(Self {
            base,
            token,
            http,
            module_call_jwks: None,
        })
    }
    /// The same client, reading the module-call JWKS at `url` instead of core's internal route
    /// (kn-dev spec p4/15 C6), with the same internal token, deadline, cap and redirect policy.
    pub fn with_module_call_jwks(mut self, url: Option<Url>) -> Self {
        self.module_call_jwks = url;
        self
    }
    fn url(&self, segments: &[&str]) -> Result<Url, Error> {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .map_err(|()| Error::Configuration)?
            .clear()
            .extend(segments);
        Ok(url)
    }
    async fn get<T: DeserializeOwned>(
        &self,
        url: Url,
        timeout: Duration,
        max: usize,
    ) -> Result<Option<T>, Error> {
        if timeout.is_zero() {
            return Err(Error::Arguments);
        }
        tokio::time::timeout(timeout, async {
            let response = self
                .http
                .get(url)
                .bearer_auth(self.token.expose())
                .send()
                .await
                .map_err(|_| Error::Transport)?;
            if response.status() == reqwest::StatusCode::NOT_FOUND {
                return Ok(None);
            }
            if !response.status().is_success() {
                return Err(Error::Status);
            }
            if response
                .content_length()
                .is_some_and(|size| size > max as u64)
            {
                return Err(Error::TooLarge);
            }
            let mut bytes = Vec::new();
            let mut stream = response.bytes_stream();
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(|_| Error::Transport)?;
                if chunk.len() > max.saturating_sub(bytes.len()) {
                    return Err(Error::TooLarge);
                }
                bytes.extend_from_slice(&chunk);
            }
            serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|_| Error::Response)
        })
        .await
        .map_err(|_| Error::Timeout)?
    }
    /// Reads the bounded body of an answer whose status the caller already checked.
    async fn body(response: reqwest::Response, max: usize) -> Result<Vec<u8>, Error> {
        if response
            .content_length()
            .is_some_and(|size| size > max as u64)
        {
            return Err(Error::TooLarge);
        }
        let mut bytes = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| Error::Transport)?;
            if chunk.len() > max.saturating_sub(bytes.len()) {
                return Err(Error::TooLarge);
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }
    /// Opens the relay credential through core's `notify.smtp` capability (spec p3/05 C14): one
    /// call per delivery attempt, no cache. The request names nothing; core chooses the
    /// credential and checks its binding. The answer's body is never logged or kept.
    pub async fn smtp_login(&self, timeout: Duration) -> Result<crate::smtp::Login, VaultError> {
        self.login_read(SMTP_CAPABILITY, "{}".to_owned(), timeout)
            .await
    }
    /// Opens `tenant`'s own relay credential through core's `notify.relay` capability (kn-dev
    /// spec p5/12 C7): one call per attempt, no cache. The request names the tenant only; core
    /// chooses the credential from the tenant's `notify.relay.credential` and checks its binding
    /// to `notify.relay.host`.
    pub async fn relay_login(
        &self,
        tenant: Uuid,
        timeout: Duration,
    ) -> Result<crate::smtp::Login, VaultError> {
        let body = serde_json::json!({ "tenantId": tenant }).to_string();
        self.login_read(RELAY_CAPABILITY, body, timeout).await
    }
    async fn login_read(
        &self,
        capability: &str,
        body: String,
        timeout: Duration,
    ) -> Result<crate::smtp::Login, VaultError> {
        let bytes = self.capability_read(capability, body, timeout).await?;
        let answer: CapabilityAnswer =
            serde_json::from_slice(&bytes).map_err(|_| VaultError::Unavailable)?;
        let login = crate::smtp::Login {
            host: answer.properties.host,
            username: answer.properties.username,
            password: answer.secret.password,
        };
        if answer.credential_type != crate::credential_types::SMTP_LOGIN
            || !crate::credential_types::valid(&login)
        {
            return Err(VaultError::Refused(Refusal::Unavailable));
        }
        Ok(login)
    }
    /// Opens the APNs key of `app_id` through core's `notify.apns` capability (kn-dev spec p8/02
    /// R52): the request names the app only; core chooses the one active `apns` platform
    /// credential bound to it. The key lives for the caller's provider token only; the answer is
    /// never logged or kept.
    pub async fn apns_key(
        &self,
        app_id: &str,
        timeout: Duration,
    ) -> Result<crate::push::apns::Key, VaultError> {
        let body = serde_json::json!({ "appId": app_id }).to_string();
        let bytes = self.capability_read(APNS_CAPABILITY, body, timeout).await?;
        let answer: ApnsAnswer =
            serde_json::from_slice(&bytes).map_err(|_| VaultError::Unavailable)?;
        if answer.credential_type != crate::credential_types::APNS
            || answer.properties.app_id != app_id
        {
            return Err(VaultError::Refused(Refusal::Unavailable));
        }
        crate::push::apns::Key::new(
            answer.properties.team_id,
            answer.properties.key_id,
            &answer.secret.auth_key,
        )
        .ok_or(VaultError::Refused(Refusal::Unavailable))
    }
    /// Opens the FCM service account of `app_id` through core's `notify.fcm` capability (kn-dev
    /// spec p10/13 R40): the request names the app only. The key lives for the caller's grant
    /// only; the answer is never logged or kept.
    pub async fn fcm_account(
        &self,
        app_id: &str,
        timeout: Duration,
    ) -> Result<crate::push::fcm::Account, VaultError> {
        let body = serde_json::json!({ "appId": app_id }).to_string();
        let bytes = self.capability_read(FCM_CAPABILITY, body, timeout).await?;
        let answer: FcmAnswer =
            serde_json::from_slice(&bytes).map_err(|_| VaultError::Unavailable)?;
        if answer.credential_type != crate::credential_types::FCM_SERVICE_ACCOUNT
            || answer.properties.app_id != app_id
        {
            return Err(VaultError::Refused(Refusal::Unavailable));
        }
        crate::push::fcm::Account::new(
            answer.properties.project_id,
            answer.properties.client_email,
            &answer.secret.private_key,
        )
        .ok_or(VaultError::Refused(Refusal::Unavailable))
    }
    /// Read a current VAPID key's public properties from the tenant/app guarded vault capability.
    /// The internal answer must have no private material on a current key request.
    pub async fn web_push_current(
        &self,
        tenant: Uuid,
        app_id: &str,
        timeout: Duration,
    ) -> Result<core_vault::web_push::Properties, VaultError> {
        use core_vault::web_push::{KeyState, Properties, TYPE};
        let body = serde_json::json!({"tenantId":tenant,"appId":app_id}).to_string();
        let bytes = self
            .capability_read("notify.web-push", body, timeout)
            .await?;
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Answer {
            #[serde(rename = "credential")]
            _credential: String,
            credential_type: String,
            properties: Value,
            #[serde(rename = "secret")]
            _secret: EmptySecret,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct EmptySecret {}
        let answer: Answer = serde_json::from_slice(&bytes).map_err(|_| VaultError::Unavailable)?;
        if answer.credential_type != TYPE {
            return Err(VaultError::Refused(Refusal::Unavailable));
        }
        Properties::parse(&answer.properties)
            .filter(|p| p.app_id == app_id && p.state == KeyState::Current)
            .ok_or(VaultError::Refused(Refusal::Unavailable))
    }
    /// Opens one browser for one send through core's `notify.web-push-delivery` capability (kn-dev
    /// spec p6/14 R13). Core's `404` (the device, member, app or key is no longer valid) is a
    /// refusal; the subscription is checked against `origins` again. Nothing is kept or logged.
    pub(crate) async fn web_push_delivery(
        &self,
        device: &WebDevice<'_>,
        origins: &[String],
        timeout: Duration,
    ) -> Result<WebDelivery, VaultError> {
        use core_vault::web_push::{Properties, Subscription, TYPE};
        let body = serde_json::json!({
            "tenantId": device.tenant,
            "memberId": device.member,
            "deviceId": device.device,
            "revision": device.revision,
        })
        .to_string();
        let bytes = zeroize::Zeroizing::new(
            self.capability_read(WEB_PUSH_DELIVERY_CAPABILITY, body, timeout)
                .await?,
        );
        let answer: WebDeliveryAnswer =
            serde_json::from_slice(&bytes).map_err(|_| VaultError::Unavailable)?;
        let refused = VaultError::Refused(Refusal::Unavailable);
        if answer.credential_type != TYPE {
            return Err(refused);
        }
        let key = Properties::parse(&answer.properties)
            .filter(|key| key.app_id == device.app_id)
            .ok_or(refused)?;
        let WebSubscription {
            endpoint,
            p256dh,
            auth,
        } = answer.secret.subscription;
        let subscription = Subscription::checked(
            endpoint.expose().clone(),
            p256dh.expose().clone(),
            auth.expose().clone(),
            origins,
        )
        .ok_or(refused)?;
        Ok(WebDelivery {
            subscription,
            key,
            private_key: answer.secret.private_key,
        })
    }
    /// Forward the exact original proof and body, never a synthesized identity or a preflight
    /// boolean. This is the single route where the shared internal token accompanies this proof.
    pub(crate) async fn web_push_enroll(
        &self,
        assertion: &reqwest::header::HeaderValue,
        bytes: axum::body::Bytes,
        request_id: &str,
        timeout: Duration,
    ) -> Result<EnrollmentReceipt, EnrollmentError> {
        if timeout.is_zero() {
            return Err(EnrollmentError::Unavailable);
        }
        let url = self
            .url(&["internal", "vault", "web-push", "enrollments"])
            .map_err(|_| EnrollmentError::Unavailable)?;
        let mut assertion = assertion.clone();
        assertion.set_sensitive(true);
        tokio::time::timeout(timeout, async {
            let response = self
                .http
                .post(url)
                .bearer_auth(self.token.expose())
                .header(reqwest::header::CONTENT_TYPE, "application/vnd.api+json")
                .header(
                    kn_service::assertion::web_enrollment::FORWARDED_HEADER,
                    assertion,
                )
                .header(kn_service::REQUEST_ID_HEADER, request_id)
                .body(bytes)
                .send()
                .await
                .map_err(|_| EnrollmentError::Unavailable)?;
            let status = response.status().as_u16();
            let bytes = Self::body(response, VAULT_RESPONSE_MAX)
                .await
                .map_err(|_| EnrollmentError::Unavailable)?;
            if matches!(status, 200 | 201) {
                let receipt: EnrollmentReceipt =
                    serde_json::from_slice(&bytes).map_err(|_| EnrollmentError::Unavailable)?;
                if receipt.created != (status == 201)
                    || receipt.id.is_nil()
                    || receipt.created_us <= 0
                    || receipt.updated_us < receipt.created_us
                {
                    return Err(EnrollmentError::Unavailable);
                }
                return Ok(receipt);
            }
            let refused: Value =
                serde_json::from_slice(&bytes).map_err(|_| EnrollmentError::Unavailable)?;
            let code = refused
                .pointer("/errors/0/code")
                .and_then(Value::as_str)
                .ok_or(EnrollmentError::Unavailable)?;
            Err(match (status, code) {
                (401, "UNAUTHORIZED") => EnrollmentError::Unauthorized,
                (403, "FORBIDDEN") => EnrollmentError::Refused,
                (400, "INVALID_PAYLOAD") => EnrollmentError::Invalid,
                (422, "PUSH_PROVIDER_UNSUPPORTED") => EnrollmentError::Unsupported,
                (409, "PUSH_DISABLED") => EnrollmentError::Disabled,
                (409, "PUSH_ENROLLMENT_REPLAY") => EnrollmentError::Replay,
                (409, "PUSH_KEY_STALE") => EnrollmentError::Stale,
                (409, "PUSH_DEVICE_LIMIT") => EnrollmentError::Limit,
                _ => EnrollmentError::Unavailable,
            })
        })
        .await
        .map_err(|_| EnrollmentError::Unavailable)?
    }

    /// One connector call through core's `POST /internal/notify/connector-calls` (kn-dev spec
    /// p10/13 R6, D3): the tenant is in the body, the caller is fixed as `kn-notify`, the
    /// delivery id is the idempotency key (R55) and the correlation lets the receipt find the
    /// delivery (R46). Bounded by `timeout`; the answer holds no credential.
    pub async fn connector_call(
        &self,
        tenant: Uuid,
        call: &ConnectorCall<'_>,
        timeout: Duration,
    ) -> Result<ConnectorAnswer, Error> {
        if timeout.is_zero() {
            return Err(Error::Timeout);
        }
        let url = self.url(&["internal", "notify", "connector-calls"])?;
        let body = serde_json::json!({
            "tenantId": tenant,
            "connector": call.connector,
            "operation": call.operation,
            "input": call.input,
            "idempotencyKey": call.idempotency_key,
            "correlation": {"kind": "notify.delivery", "id": call.idempotency_key},
            "timeoutMs": u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
        })
        .to_string();
        tokio::time::timeout(timeout.saturating_add(Duration::from_secs(1)), async {
            let response = self
                .http
                .post(url)
                .bearer_auth(self.token.expose())
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body)
                .send()
                .await
                .map_err(|_| Error::Transport)?;
            let status = response.status().as_u16();
            let bytes = Self::body(response, VAULT_RESPONSE_MAX).await?;
            if status != 200 {
                return Ok(ConnectorAnswer::Refused(status));
            }
            let value: serde_json::Value =
                serde_json::from_slice(&bytes).map_err(|_| Error::Response)?;
            Ok(ConnectorAnswer::Done {
                status: value
                    .get("status")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                error: value
                    .pointer("/error/name")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned),
            })
        })
        .await
        .map_err(|_| Error::Timeout)?
    }
    /// One capability read: the bounded `200` body, a `422`'s refusal code, else unavailable.
    async fn capability_read(
        &self,
        capability: &str,
        body: String,
        timeout: Duration,
    ) -> Result<Vec<u8>, VaultError> {
        if timeout.is_zero() {
            return Err(VaultError::Unavailable);
        }
        let url = self
            .url(&["internal", "vault", "capabilities", capability, "reads"])
            .map_err(|_| VaultError::Unavailable)?;
        tokio::time::timeout(timeout, async {
            let response = self
                .http
                .post(url)
                .bearer_auth(self.token.expose())
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body)
                .send()
                .await
                .map_err(|_| VaultError::Unavailable)?;
            let status = response.status();
            if status == reqwest::StatusCode::UNPROCESSABLE_ENTITY {
                let bytes = Self::body(response, VAULT_RESPONSE_MAX)
                    .await
                    .map_err(|_| VaultError::Unavailable)?;
                let code = serde_json::from_slice::<Refused>(&bytes)
                    .ok()
                    .and_then(|refused| refused.errors.into_iter().next())
                    .map(|error| Refusal::of(&error.code))
                    .unwrap_or(Refusal::Unavailable);
                return Err(VaultError::Refused(code));
            }
            // This capability refuses with one `404`; any other route's is an older core's.
            if status == reqwest::StatusCode::NOT_FOUND
                && capability == WEB_PUSH_DELIVERY_CAPABILITY
            {
                return Err(VaultError::Refused(Refusal::Unavailable));
            }
            if status != reqwest::StatusCode::OK {
                return Err(VaultError::Unavailable);
            }
            Self::body(response, VAULT_RESPONSE_MAX)
                .await
                .map_err(|_| VaultError::Unavailable)
        })
        .await
        .map_err(|_| VaultError::Unavailable)?
    }
    /// Core's `module-call` ring (`GET /internal/modules/module-call-jwks`, kn-dev spec p4/07
    /// C18): the raw JWK set, within `timeout` and [`kn_jose::jwk::MAX_JWKS_BYTES`], no redirect.
    pub async fn module_call_jwks(&self, timeout: Duration) -> Result<Vec<u8>, Error> {
        if timeout.is_zero() {
            return Err(Error::Arguments);
        }
        let url = match &self.module_call_jwks {
            Some(url) => url.clone(),
            None => self.url(&["internal", "modules", "module-call-jwks"])?,
        };
        tokio::time::timeout(timeout, async {
            let response = self
                .http
                .get(url)
                .bearer_auth(self.token.expose())
                .send()
                .await
                .map_err(|_| Error::Transport)?;
            if response.status() != reqwest::StatusCode::OK {
                return Err(Error::Status);
            }
            Self::body(response, kn_jose::jwk::MAX_JWKS_BYTES).await
        })
        .await
        .map_err(|_| Error::Timeout)?
    }
    /// The report file `id` of `tenant` for `recipient`, whose it must be, with the type core says
    /// it has (kn-dev spec p11/05 R22): at most `max` bytes, read whole within `timeout`.
    pub async fn report_file(
        &self,
        tenant: Uuid,
        id: Uuid,
        recipient: Uuid,
        timeout: Duration,
        max: usize,
    ) -> Result<(String, Vec<u8>), FileError> {
        let url = self.url(&[
            "internal",
            "report-files",
            &tenant.to_string(),
            &id.to_string(),
            "content",
        ]);
        self.file(url, Some(recipient), timeout, max).await
    }
    /// The file `part` of the report delivery `id` of `tenant`, as [`Client::report_file`] reads one
    /// (kn-dev spec p11/06 R20): for the user `recipient`, or `None` for the address the delivery
    /// itself names, which core knows and this call does not repeat.
    pub async fn report_delivery_file(
        &self,
        tenant: Uuid,
        id: Uuid,
        part: crate::attachments::Part,
        recipient: Option<Uuid>,
        timeout: Duration,
        max: usize,
    ) -> Result<(String, Vec<u8>), FileError> {
        let url = self.url(&[
            "internal",
            "report-deliveries",
            &tenant.to_string(),
            &id.to_string(),
            "files",
            part.as_str(),
        ]);
        self.file(url, recipient, timeout, max).await
    }
    async fn file(
        &self,
        url: Result<Url, Error>,
        recipient: Option<Uuid>,
        timeout: Duration,
        max: usize,
    ) -> Result<(String, Vec<u8>), FileError> {
        let mut url = url.map_err(|_| FileError::Unavailable)?;
        if let Some(recipient) = recipient {
            url.query_pairs_mut()
                .append_pair("recipient", &recipient.to_string());
        }
        let read = async {
            let response = self
                .http
                .get(url)
                .bearer_auth(self.token.expose())
                .send()
                .await
                .map_err(|_| FileError::Unavailable)?;
            match response.status() {
                reqwest::StatusCode::OK => {}
                // Gone, or not this person's to have any more.
                reqwest::StatusCode::NOT_FOUND | reqwest::StatusCode::CONFLICT => {
                    return Err(FileError::Gone);
                }
                _ => return Err(FileError::Unavailable),
            }
            let media_type = response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_owned();
            let bytes = Self::body(response, max)
                .await
                .map_err(|error| match error {
                    Error::TooLarge => FileError::TooLarge,
                    _ => FileError::Unavailable,
                })?;
            Ok((media_type, bytes))
        };
        tokio::time::timeout(timeout, read)
            .await
            .map_err(|_| FileError::Unavailable)?
    }
    /// Reads current routability and display context.
    pub async fn tenant(&self, tenant: Uuid, timeout: Duration) -> Result<Option<Tenant>, Error> {
        let value: Option<Tenant> = self
            .get(
                self.url(&["internal", "tenants", &tenant.to_string()])?,
                timeout,
                IDENTITY_RESPONSE_MAX,
            )
            .await?;
        if value.as_ref().is_some_and(|value| value.id != tenant) {
            return Err(Error::Response);
        }
        Ok(value)
    }
    /// Reads current permissions after verifying the signed assertion. `assignment` is the
    /// assertion's `aid` (kn-dev spec p9/02 C14): core answers that assignment's permissions,
    /// and without one the user's status only (no permissions), as for a push's recipient.
    pub async fn principal(
        &self,
        tenant: Uuid,
        user: Uuid,
        assignment: Option<Uuid>,
        timeout: Duration,
    ) -> Result<Option<Principal>, Error> {
        let mut url = self.url(&[
            "internal",
            "principals",
            &tenant.to_string(),
            &user.to_string(),
        ])?;
        if let Some(assignment) = assignment {
            url.query_pairs_mut()
                .append_pair("orgAssignment", &assignment.to_string());
        }
        let value: Option<Principal> = self.get(url, timeout, IDENTITY_RESPONSE_MAX).await?;
        if value
            .as_ref()
            .is_some_and(|value| value.tenant_id != tenant || value.user_id != user)
        {
            return Err(Error::Response);
        }
        Ok(value)
    }
    /// The via-keyed principal read of a delegated request (kn-dev spec p8/06 R5(a)): the meet of
    /// `user`, read at `assignment` (the assertion's `aid`, kn-dev spec p9/02 C14), and the
    /// install whose service principal is `via`. An unknown `via` is `None`.
    pub async fn principal_via(
        &self,
        tenant: Uuid,
        user: Uuid,
        assignment: Uuid,
        via: Uuid,
        timeout: Duration,
    ) -> Result<Option<ViaPrincipal>, Error> {
        let mut url = self.url(&[
            "internal",
            "principals",
            &tenant.to_string(),
            &user.to_string(),
        ])?;
        url.query_pairs_mut()
            .append_pair("orgAssignment", &assignment.to_string())
            .append_pair("via", &via.to_string());
        let value: Option<ViaPrincipal> = self.get(url, timeout, IDENTITY_RESPONSE_MAX).await?;
        if value.as_ref().is_some_and(|value| {
            value.principal.tenant_id != tenant
                || value.principal.user_id != user
                || value.via != via
        }) {
            return Err(Error::Response);
        }
        Ok(value)
    }
    /// One bounded `POST` of an operation-plan route: the status and its answer.
    async fn plan_post(
        &self,
        url: Url,
        body: &Value,
        timeout: Duration,
    ) -> Result<(u16, Vec<u8>), Error> {
        if timeout.is_zero() {
            return Err(Error::Arguments);
        }
        tokio::time::timeout(timeout, async {
            let response = self
                .http
                .post(url)
                .bearer_auth(self.token.expose())
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(serde_json::to_vec(body).map_err(|_| Error::Arguments)?)
                .send()
                .await
                .map_err(|_| Error::Transport)?;
            let status = response.status().as_u16();
            let bytes = Self::body(response, PLAN_RESPONSE_MAX).await?;
            Ok((status, bytes))
        })
        .await
        .map_err(|_| Error::Timeout)?
    }
    /// `POST /internal/operation-plans/{plan}/reservations` (kn-dev spec p8/06 R12): `204` is
    /// [`Reserved::Reserved`], a `409 PLAN_MISMATCH` its reason, anything else an error.
    pub async fn reserve_plan(
        &self,
        plan: Uuid,
        reservation: &Value,
        timeout: Duration,
    ) -> Result<Reserved, Error> {
        let url = self.url(&[
            "internal",
            "operation-plans",
            &plan.to_string(),
            "reservations",
        ])?;
        match self.plan_post(url, reservation, timeout).await? {
            (204, _) => Ok(Reserved::Reserved),
            (409, bytes) => mismatch_reason(&bytes)
                .map(Reserved::Mismatch)
                .ok_or(Error::Response),
            _ => Err(Error::Status),
        }
    }
    /// `POST /internal/operation-plans/{plan}/outcomes`: the answer's status and at most
    /// [`MAX_OUTCOME_CODES`] error codes, each at most [`MAX_OUTCOME_CODE_CHARS`].
    pub async fn plan_outcome(
        &self,
        plan: Uuid,
        tenant: Uuid,
        status: u16,
        codes: &[String],
        timeout: Duration,
    ) -> Result<(), Error> {
        let codes: Vec<&String> = codes
            .iter()
            .filter(|code| !code.is_empty() && code.chars().count() <= MAX_OUTCOME_CODE_CHARS)
            .take(MAX_OUTCOME_CODES)
            .collect();
        let url = self.url(&["internal", "operation-plans", &plan.to_string(), "outcomes"])?;
        let body = serde_json::json!({"tenantId": tenant, "status": status, "errorCodes": codes});
        match self.plan_post(url, &body, timeout).await? {
            (204, _) => Ok(()),
            _ => Err(Error::Status),
        }
    }
    /// Reads only the bounded locale candidates. No unfiltered template request exists.
    /// `org_node` (kn-dev spec p9/08 R18) asks for the brand at that node; `None` is the root.
    pub async fn templates(
        &self,
        tenant: Uuid,
        key: &str,
        candidates: &[String],
        org_node: Option<Uuid>,
        timeout: Duration,
    ) -> Result<Option<Templates>, Error> {
        if key.is_empty()
            || key.len() > 100
            || !key.bytes().all(|byte| {
                byte.is_ascii_lowercase()
                    || byte.is_ascii_digit()
                    || matches!(byte, b'.' | b'_' | b'-')
            })
            || candidates.is_empty()
            || candidates.len() > 3
            || candidates
                .iter()
                .any(|tag| crate::locale::normalize(tag).as_ref() != Some(tag))
            || candidates
                .iter()
                .enumerate()
                .any(|(index, tag)| candidates[..index].contains(tag))
        {
            return Err(Error::Arguments);
        }
        let mut url = self.url(&["internal", "message-templates", &tenant.to_string(), key])?;
        url.query_pairs_mut()
            .append_pair("locales", &candidates.join(","));
        if let Some(node) = org_node {
            url.query_pairs_mut()
                .append_pair("orgNode", &node.to_string());
        }
        let value: Option<Templates> = self.get(url, timeout, TEMPLATE_RESPONSE_MAX).await?;
        let Some(value) = value else { return Ok(None) };
        if value.key != key
            || value.variants.len() > 3
            || value.variants.iter().any(|variant| {
                variant.version < 1
                    || serde_json::to_writer(SchemaBytes(0), &variant.variables).is_err()
                    || variant.subject.len() > 512 * 1024
                    || variant.html.len() > 512 * 1024
                    || variant
                        .text
                        .as_ref()
                        .is_some_and(|text| text.len() > 512 * 1024)
                    || crate::locale::normalize(&variant.locale)
                        .is_none_or(|tag| !candidates.contains(&tag))
            })
        {
            return Err(Error::Response);
        }
        Ok(Some(value))
    }
    /// `notify.from.name` at `org_node` of `tenant` (kn-dev spec p9/08 R20, R21): core's
    /// `GET /internal/settings/effective/{tenantId}?orgNode=…&key=notify.from.name`, internal
    /// token, within `timeout`, read fresh for each attempt. `None` when the effective value is
    /// `null`, which means "as today": the caller uses the root's name. A missing tenant, any
    /// other status, a malformed answer or a value that is not a string or `null` is an error.
    pub async fn from_name_at(
        &self,
        tenant: Uuid,
        org_node: Uuid,
        timeout: Duration,
    ) -> Result<Option<String>, Error> {
        self.string_at(tenant, org_node, FROM_NAME, 100, timeout)
            .await
    }
    /// `notify.relay.from-address` at `org_node` of `tenant` (kn-dev spec p9/10 R34): the same
    /// effective read as [`Self::from_name_at`], for an attempt through the tenant's own relay. The
    /// effective value inherits down the tree, so a node without its own address answers its
    /// nearest ancestor's, else the tenant's; `None` is a `null` there (no From address:
    /// `RELAY_NOT_CONFIGURED`, as at the root). A value that is not an addr-spec of at most 254
    /// characters is an error.
    pub async fn relay_from_address_at(
        &self,
        tenant: Uuid,
        org_node: Uuid,
        timeout: Duration,
    ) -> Result<Option<String>, Error> {
        let address = self
            .string_at(tenant, org_node, RELAY_FROM_ADDRESS, 254, timeout)
            .await?;
        match address {
            Some(address) if !address.contains('@') || address.chars().any(char::is_control) => {
                Err(Error::Response)
            }
            address => Ok(address),
        }
    }
    /// One string setting's effective value at a node: `None` for `null`; another node, another
    /// tenant, no value, another type or more than `max_chars` characters is an error.
    async fn string_at(
        &self,
        tenant: Uuid,
        org_node: Uuid,
        key: &str,
        max_chars: usize,
        timeout: Duration,
    ) -> Result<Option<String>, Error> {
        let mut url = self.url(&["internal", "settings", "effective", &tenant.to_string()])?;
        url.query_pairs_mut()
            .append_pair("orgNode", &org_node.to_string())
            .append_pair("key", key);
        let value: Effective = self
            .get(url, timeout, EFFECTIVE_RESPONSE_MAX)
            .await?
            .ok_or(Error::Status)?;
        if value.tenant_id != tenant || value.org_node_id.is_some_and(|node| node != org_node) {
            return Err(Error::Response);
        }
        match value.settings.get(key).map(|entry| &entry.value) {
            Some(Value::Null) => Ok(None),
            Some(Value::String(text)) if text.chars().count() <= max_chars => {
                Ok(Some(text.clone()))
            }
            _ => Err(Error::Response),
        }
    }
    async fn post<T: DeserializeOwned>(
        &self,
        url: Url,
        body: &Value,
        timeout: Duration,
        max: usize,
    ) -> Result<Option<T>, Error> {
        if timeout.is_zero() {
            return Err(Error::Arguments);
        }
        tokio::time::timeout(timeout, async {
            let response = self
                .http
                .post(url)
                .bearer_auth(self.token.expose())
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(serde_json::to_vec(body).map_err(|_| Error::Arguments)?)
                .send()
                .await
                .map_err(|_| Error::Transport)?;
            if response.status() == reqwest::StatusCode::NOT_FOUND {
                return Ok(None);
            }
            if !response.status().is_success() {
                return Err(Error::Status);
            }
            let bytes = Self::body(response, max).await?;
            serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|_| Error::Response)
        })
        .await
        .map_err(|_| Error::Timeout)?
    }
    /// The reason `address` (already lower-cased) is suppressed in the tenant, if it is (kn-dev
    /// spec p5/13 C3): core's `lookups` on `email-suppressions` (C24), which compares with ASCII
    /// case folded. A tenant core does not route is an error, as no send reaches here for one.
    pub async fn suppression(
        &self,
        tenant: Uuid,
        address: &str,
        timeout: Duration,
    ) -> Result<Option<Reason>, Error> {
        let url = self.url(&[
            "internal",
            "tenants",
            &tenant.to_string(),
            "module-records",
            SUPPRESSIONS,
            "lookups",
        ])?;
        let body = serde_json::json!({"field": "address", "value": address});
        let records: Records = self
            .post(url, &body, timeout, RECORDS_RESPONSE_MAX)
            .await?
            .ok_or(Error::Status)?;
        // One record per address (C1); the widest reason wins if a race left two.
        let reasons = records
            .records
            .iter()
            .map(|record| Reason::of(&record.reason).ok_or(Error::Response))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(reasons
            .iter()
            .copied()
            .find(|reason| *reason == Reason::Bounce)
            .or_else(|| reasons.first().copied()))
    }
    /// Adds `entry` once (C5): a new record, nothing, or a narrower reason widened to `BOUNCE`.
    /// `None` when core does not route the tenant.
    pub async fn suppress(
        &self,
        tenant: Uuid,
        entry: &Suppression<'_>,
        timeout: Duration,
    ) -> Result<Option<Outcome>, Error> {
        let url = self.url(&[
            "internal",
            "tenants",
            &tenant.to_string(),
            "module-records",
            SUPPRESSIONS,
            "upserts",
        ])?;
        let mut create = serde_json::Map::new();
        create.insert("address".to_owned(), entry.address.into());
        create.insert("reason".to_owned(), entry.reason.as_str().into());
        if let Some(message) = entry.message {
            create.insert("message".to_owned(), message.to_string().into());
        }
        if let Some(feedback) = entry.feedback_id {
            create.insert("feedbackId".to_owned(), feedback.into());
        }
        if let Some(detail) = entry.detail {
            create.insert("detail".to_owned(), detail.into());
        }
        let widen = (entry.reason == Reason::Bounce).then(|| {
            let mut set = create.clone();
            set.remove("address");
            serde_json::json!({
                "when": {"field": "reason", "in": ["UNSUBSCRIBE", "COMPLAINT", "MANUAL"]},
                "set": set,
            })
        });
        let body = serde_json::json!({
            "match": {"field": "address", "value": entry.address},
            "create": create,
            "widen": widen,
        });
        let answer: Option<Upserted> = self.post(url, &body, timeout, RECORDS_RESPONSE_MAX).await?;
        Ok(answer.map(|answer| answer.outcome))
    }
    /// Asks core to stop the schedule `schedule` for `recipient` alone (kn-dev spec p11/06 R19).
    /// Anything but core's `204` is an error: nothing else is ever done instead.
    pub async fn stop_report_schedule(
        &self,
        tenant: Uuid,
        schedule: Uuid,
        recipient: &StopFor<'_>,
        timeout: Duration,
    ) -> Result<(), Error> {
        if timeout.is_zero() {
            return Err(Error::Arguments);
        }
        let url = self.url(&["internal", "report-schedule-stops"])?;
        let mut body = serde_json::json!({"tenantId": tenant, "scheduleId": schedule});
        match recipient {
            StopFor::User(user) => body["userId"] = user.to_string().into(),
            StopFor::Address(address) => body["address"] = address.expose().as_str().into(),
        }
        let asked = self
            .http
            .post(url)
            .bearer_auth(self.token.expose())
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(serde_json::to_vec(&body).map_err(|_| Error::Arguments)?)
            .send();
        let response = tokio::time::timeout(timeout, asked)
            .await
            .map_err(|_| Error::Timeout)?
            .map_err(|_| Error::Transport)?;
        if response.status() == reqwest::StatusCode::NO_CONTENT {
            Ok(())
        } else {
            Err(Error::Status)
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt as _, AsyncWriteExt as _},
        net::TcpListener,
    };

    async fn server(
        response: &'static str,
        delay: Duration,
    ) -> (Client, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut bytes = Vec::new();
            let mut chunk = [0; 1024];
            while !bytes.windows(4).any(|value| value == b"\r\n\r\n") {
                let count = socket.read(&mut chunk).await.unwrap();
                if count == 0 {
                    break;
                }
                bytes.extend_from_slice(&chunk[..count]);
            }
            tokio::time::sleep(delay).await;
            let _ = socket.write_all(response.as_bytes()).await;
            String::from_utf8(bytes).unwrap()
        });
        (
            Client::new(base, Secret::new("test-token".to_owned())).unwrap(),
            task,
        )
    }

    /// Kn-dev spec p6/14 A1: core gets the caller's own assertion and the exact bytes beside the
    /// internal token, and each of its refusals keeps its meaning; any other answer is unavailable.
    #[tokio::test]
    async fn an_enrollment_forwards_the_original_proof_and_body() {
        use axum::{extract::State, http::StatusCode, response::IntoResponse as _, routing::post};
        type Seen = std::sync::Arc<std::sync::Mutex<Vec<(axum::http::HeaderMap, Vec<u8>)>>>;
        type Shared = (Seen, StatusCode, String);
        let error = |code: &str| format!(r#"{{"errors":[{{"code":"{code}"}}]}}"#);
        let id = Uuid::now_v7();
        let receipt = |created: bool| {
            format!(
                r#"{{"id":"{id}","keyVersion":"v1","locale":"en","createdUs":1,"updatedUs":2,"created":{created}}}"#
            )
        };
        for (status, body, expected) in [
            (201, receipt(true), Ok(true)),
            (200, receipt(false), Ok(false)),
            (200, receipt(true), Err(EnrollmentError::Unavailable)),
            (
                401,
                error("UNAUTHORIZED"),
                Err(EnrollmentError::Unauthorized),
            ),
            (403, error("FORBIDDEN"), Err(EnrollmentError::Refused)),
            (400, error("INVALID_PAYLOAD"), Err(EnrollmentError::Invalid)),
            (
                422,
                error("PUSH_PROVIDER_UNSUPPORTED"),
                Err(EnrollmentError::Unsupported),
            ),
            (409, error("PUSH_DISABLED"), Err(EnrollmentError::Disabled)),
            (
                409,
                error("PUSH_ENROLLMENT_REPLAY"),
                Err(EnrollmentError::Replay),
            ),
            (409, error("PUSH_KEY_STALE"), Err(EnrollmentError::Stale)),
            (409, error("PUSH_DEVICE_LIMIT"), Err(EnrollmentError::Limit)),
            (
                409,
                error("SOMETHING_NEW"),
                Err(EnrollmentError::Unavailable),
            ),
            (404, error("NOT_FOUND"), Err(EnrollmentError::Unavailable)),
            (
                503,
                "not json".to_owned(),
                Err(EnrollmentError::Unavailable),
            ),
        ] {
            let seen = Seen::default();
            let app = axum::Router::new()
                .route(
                    "/internal/vault/web-push/enrollments",
                    post(
                        |State((seen, status, body)): State<Shared>,
                         headers: axum::http::HeaderMap,
                         bytes: axum::body::Bytes| async move {
                            seen.lock().unwrap().push((headers, bytes.to_vec()));
                            (status, body).into_response()
                        },
                    ),
                )
                .with_state((seen.clone(), StatusCode::from_u16(status).unwrap(), body));
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
            let served = tokio::spawn(async move { axum::serve(listener, app).await });
            let client = Client::new(base, Secret::new("test-token".to_owned())).unwrap();
            let raw: &[u8] = b"{ \"data\": 1 }";
            let answer = client
                .web_push_enroll(
                    &reqwest::header::HeaderValue::from_static("the.original.assertion"),
                    axum::body::Bytes::from_static(raw),
                    "request-1",
                    Duration::from_secs(5),
                )
                .await
                .map(|receipt| receipt.created);
            served.abort();
            assert_eq!(answer, expected, "{status}");
            let seen = seen.lock().unwrap();
            let [(headers, bytes)] = seen.as_slice() else {
                panic!("one request")
            };
            assert_eq!(bytes, raw, "the bytes are not serialized again");
            assert_eq!(headers["authorization"], "Bearer test-token");
            assert_eq!(
                headers[kn_service::assertion::web_enrollment::FORWARDED_HEADER],
                "the.original.assertion"
            );
            assert!(!headers.contains_key(kn_service::assertion::HEADER));
        }
    }

    /// Kn-dev spec p4/15 C6: the override is fetched instead of core's route, with the token.
    #[tokio::test]
    async fn module_call_jwks_reads_the_override_when_set() {
        let body = r#"{"keys":[]}"#;
        let (client, request) = server(
            "HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"keys\":[]}",
            Duration::ZERO,
        )
        .await;
        let mut kit = client.base.clone();
        kit.set_path("/kit/module-call-jwks");
        let client = client.with_module_call_jwks(Some(kit));
        let bytes = client
            .module_call_jwks(Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(bytes, body.as_bytes());
        let request = request.await.unwrap();
        assert!(
            request.starts_with("GET /kit/module-call-jwks HTTP/1.1"),
            "{request}"
        );
        assert!(
            request
                .to_ascii_lowercase()
                .contains("authorization: bearer test-token")
        );
    }

    #[tokio::test]
    async fn chunked_oversize_refuses_before_json_decode() {
        let (client, request) = server("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n8\r\nnot-json\r\n8\r\nSECRET!!\r\n0\r\n\r\n",Duration::ZERO).await;
        let result: Result<Option<Value>, _> = client
            .get(
                client.url(&["internal", "test"]).unwrap(),
                Duration::from_secs(2),
                10,
            )
            .await;
        assert_eq!(result, Err(Error::TooLarge));
        assert!(
            request
                .await
                .unwrap()
                .contains("authorization: Bearer test-token")
        );
    }

    #[tokio::test]
    async fn declared_size_and_error_bodies_are_not_decoded() {
        let (client, task) = server(
            "HTTP/1.1 200 OK\r\nContent-Length: 999999\r\nConnection: close\r\n\r\n",
            Duration::ZERO,
        )
        .await;
        let result: Result<Option<Value>, _> = client
            .get(client.url(&["test"]).unwrap(), Duration::from_secs(2), 10)
            .await;
        assert_eq!(result, Err(Error::TooLarge));
        task.await.unwrap();
        let (client, task) = server(
            "HTTP/1.1 503 Unavailable\r\nContent-Length: 6\r\nConnection: close\r\n\r\nSECRET",
            Duration::ZERO,
        )
        .await;
        let result: Result<Option<Value>, _> = client
            .get(client.url(&["test"]).unwrap(), Duration::from_secs(2), 10)
            .await;
        assert_eq!(result, Err(Error::Status));
        assert!(!format!("{result:?}").contains("SECRET"));
        task.await.unwrap();
    }

    #[tokio::test]
    async fn timeout_covers_waiting_for_response_headers() {
        let (client, task) = server(
            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n",
            Duration::from_millis(100),
        )
        .await;
        let result: Result<Option<Value>, _> = client
            .get(
                client.url(&["test"]).unwrap(),
                Duration::from_millis(10),
                10,
            )
            .await;
        assert_eq!(result, Err(Error::Timeout));
        task.await.unwrap();
    }

    #[tokio::test]
    async fn template_request_is_filtered_and_preserves_authored_locale() {
        let (client, task) = server("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"key\":\"user.invite\",\"variants\":[{\"locale\":\"en-US\",\"subject\":\"Hi\",\"html\":\"Hi\",\"text\":null,\"variables\":{\"type\":\"object\"},\"version\":2}]}",Duration::ZERO).await;
        let templates = client
            .templates(
                Uuid::nil(),
                "user.invite",
                &["en-us".to_owned(), "en".to_owned()],
                None,
                Duration::from_secs(2),
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(templates.variants[0].locale, "en-US");
        // An answer without `brand` (a core older than kn-dev spec p5/02) has none.
        assert!(
            templates.brand.logo_url.is_none()
                && templates.brand.primary_color.is_none()
                && templates.brand.name.is_none()
        );
        let request = task.await.unwrap();
        assert!(request.starts_with("GET /internal/message-templates/00000000-0000-0000-0000-000000000000/user.invite?locales=en-us%2Cen HTTP/1.1"));
    }

    /// Kn-dev spec p5/02 C17; p9/08 R18: the read names the message's node, and the brand
    /// carries the name at it.
    #[tokio::test]
    async fn template_answer_carries_the_brand() {
        let (client, task) = server("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"key\":\"user.invite\",\"variants\":[{\"locale\":\"en\",\"subject\":\"Hi\",\"html\":\"Hi\",\"text\":null,\"variables\":{\"type\":\"object\"},\"version\":1}],\"brand\":{\"logoUrl\":\"https://cdn.example.com/logo.png\",\"primaryColor\":null,\"name\":\"North\"}}",Duration::ZERO).await;
        let node = Uuid::from_u128(7);
        let templates = client
            .templates(
                Uuid::nil(),
                "user.invite",
                &["en".to_owned()],
                Some(node),
                Duration::from_secs(2),
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            templates.brand.logo_url.as_deref(),
            Some("https://cdn.example.com/logo.png")
        );
        assert!(templates.brand.primary_color.is_none());
        assert_eq!(templates.brand.name.as_deref(), Some("North"));
        let request = task.await.unwrap();
        assert!(
            request.starts_with(&format!(
                "GET /internal/message-templates/00000000-0000-0000-0000-000000000000/user.invite?locales=en&orgNode={node} HTTP/1.1"
            )),
            "{request}"
        );
    }

    /// Kn-dev spec p9/08 R20, R21: the From name at a node is core's effective read of the one
    /// key at that node; `null` is "as today"; another tenant, node or shape is an error.
    #[tokio::test]
    async fn from_name_at_reads_the_effective_route() {
        let node = Uuid::from_u128(7);
        let (client, task) = server("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"tenantId\":\"00000000-0000-0000-0000-000000000000\",\"orgNodeId\":\"00000000-0000-0000-0000-000000000007\",\"settings\":{\"notify.from.name\":{\"value\":\"North Support\",\"source\":{\"scope\":\"org-node\",\"scopeId\":\"00000000-0000-0000-0000-000000000007\"}}}}", Duration::ZERO).await;
        let name = client
            .from_name_at(Uuid::nil(), node, Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(name.as_deref(), Some("North Support"));
        let request = task.await.unwrap();
        assert!(
            request.starts_with(&format!(
                "GET /internal/settings/effective/00000000-0000-0000-0000-000000000000?orgNode={node}&key=notify.from.name HTTP/1.1"
            )),
            "{request}"
        );
        assert!(request.contains("authorization: Bearer "));
        // A deleted node reads as the root (`orgNodeId` null); a null value is "as today".
        let (client, task) = server("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"tenantId\":\"00000000-0000-0000-0000-000000000000\",\"orgNodeId\":null,\"settings\":{\"notify.from.name\":{\"value\":null,\"source\":{\"scope\":\"default\"}}}}", Duration::ZERO).await;
        assert_eq!(
            client
                .from_name_at(Uuid::nil(), node, Duration::from_secs(2))
                .await,
            Ok(None)
        );
        task.await.unwrap();
        for answer in [
            // Another node, another tenant, no value, a number, another status.
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"tenantId\":\"00000000-0000-0000-0000-000000000000\",\"orgNodeId\":\"00000000-0000-0000-0000-000000000008\",\"settings\":{\"notify.from.name\":{\"value\":\"x\",\"source\":{\"scope\":\"org-node\"}}}}",
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"tenantId\":\"00000000-0000-0000-0000-000000000001\",\"orgNodeId\":null,\"settings\":{\"notify.from.name\":{\"value\":\"x\",\"source\":{\"scope\":\"tenant\"}}}}",
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"tenantId\":\"00000000-0000-0000-0000-000000000000\",\"orgNodeId\":null,\"settings\":{}}",
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"tenantId\":\"00000000-0000-0000-0000-000000000000\",\"orgNodeId\":null,\"settings\":{\"notify.from.name\":{\"value\":3,\"source\":{\"scope\":\"tenant\"}}}}",
            "HTTP/1.1 503 Service Unavailable\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 404 Not Found\r\nConnection: close\r\n\r\n",
        ] {
            let (client, task) = server(answer, Duration::ZERO).await;
            assert!(
                client
                    .from_name_at(Uuid::nil(), node, Duration::from_secs(2))
                    .await
                    .is_err(),
                "{answer}"
            );
            task.await.unwrap();
        }
    }

    /// Kn-dev spec p9/10 R34: the relay's From address at a node is the same effective read of
    /// its one key; `null` is no address; a value that is no address is an error.
    #[tokio::test]
    async fn relay_from_address_at_reads_the_effective_route() {
        let node = Uuid::from_u128(7);
        let (client, task) = server("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"tenantId\":\"00000000-0000-0000-0000-000000000000\",\"orgNodeId\":\"00000000-0000-0000-0000-000000000007\",\"settings\":{\"notify.relay.from-address\":{\"value\":\"support@north.example\",\"source\":{\"scope\":\"org-node\"}}}}", Duration::ZERO).await;
        let address = client
            .relay_from_address_at(Uuid::nil(), node, Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(address.as_deref(), Some("support@north.example"));
        let request = task.await.unwrap();
        assert!(
            request.starts_with(&format!(
                "GET /internal/settings/effective/00000000-0000-0000-0000-000000000000?orgNode={node}&key=notify.relay.from-address HTTP/1.1"
            )),
            "{request}"
        );
        for answer in [
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"tenantId\":\"00000000-0000-0000-0000-000000000000\",\"orgNodeId\":null,\"settings\":{\"notify.relay.from-address\":{\"value\":\"not-an-address\",\"source\":{\"scope\":\"tenant\"}}}}",
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"tenantId\":\"00000000-0000-0000-0000-000000000000\",\"orgNodeId\":null,\"settings\":{\"notify.from.name\":{\"value\":\"x@y.example\",\"source\":{\"scope\":\"tenant\"}}}}",
        ] {
            let (client, task) = server(answer, Duration::ZERO).await;
            assert!(
                client
                    .relay_from_address_at(Uuid::nil(), node, Duration::from_secs(2))
                    .await
                    .is_err(),
                "{answer}"
            );
            task.await.unwrap();
        }
    }

    #[tokio::test]
    async fn out_of_candidate_response_is_refused() {
        let (client, task) = server("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"key\":\"user.invite\",\"variants\":[{\"locale\":\"fr\",\"subject\":\"Hi\",\"html\":\"Hi\",\"text\":null,\"variables\":{},\"version\":1}]}",Duration::ZERO).await;
        assert!(matches!(
            client
                .templates(
                    Uuid::nil(),
                    "user.invite",
                    &["en".to_owned()],
                    None,
                    Duration::from_secs(2)
                )
                .await,
            Err(Error::Response)
        ));
        task.await.unwrap();
    }
}
