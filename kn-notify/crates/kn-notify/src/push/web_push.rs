//! P6.14 R2/R4/R5: the closed browser payload and the push-service transport. [`Channel`] holds
//! the process's push services (R12, R16) with the egress client that reaches them; enrollment
//! (`push::api`) and the delivery worker (`push::worker`) share it.
mod crypto;

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use core_vault::web_push::{Properties, Subscription, provider::Providers};
use kn_config::Secret;
use kn_egress::{Egress, EgressError, Request};
use reqwest::{
    Method, StatusCode,
    header::{self, HeaderMap, HeaderValue},
};
use serde::Serialize;
use url::Url;
use uuid::Uuid;

const MAX_PLAINTEXT: usize = 3993;
const MAX_TTL: u32 = 86_400;
const MAX_RETRY: Duration = Duration::from_secs(3600);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const CALL_TIMEOUT: Duration = Duration::from_secs(15);

/// Static refusal codes. No endpoint, subscription, token, response or key enters an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// A push service that is not on the list, or a forbidden DNS result.
    #[error("Web Push destination refused")]
    Destination,
    /// Current provider policy or guarded network lookup unavailable.
    #[error("Web Push transport unavailable")]
    Unavailable,
    /// Invalid or excessive browser payload.
    #[error("Web Push payload refused")]
    Payload,
    /// Key mismatch, invalid signing key or protective operation failed.
    #[error("Web Push protection failed")]
    Crypto,
}

pub(crate) use core_vault::web_push::provider::ProviderPolicy;

impl From<core_vault::web_push::provider::Error> for Error {
    fn from(error: core_vault::web_push::provider::Error) -> Self {
        match error {
            core_vault::web_push::provider::Error::Destination
            | core_vault::web_push::provider::Error::Unsupported => Self::Destination,
            core_vault::web_push::provider::Error::Unavailable => Self::Unavailable,
        }
    }
}

/// The push services of this process and the client that reaches them. A stand-in (R16) has its
/// own client, which trusts its CA only; no other call of the service does.
#[derive(Clone)]
pub struct Channel {
    providers: Providers,
    egress: Option<Arc<Egress>>,
}

impl Channel {
    /// The channel over `providers`; `roots` is the service's own TLS trust.
    pub fn new(providers: Providers, roots: &kn_egress::Roots) -> Self {
        let egress = Egress::new(providers.roots(roots)).ok().map(Arc::new);
        Self { providers, egress }
    }

    /// The exact origins a subscription may name.
    pub fn origins(&self) -> &[String] {
        self.providers.origins()
    }

    /// Whether browsers can be reached at all (R10).
    pub fn usable(&self) -> bool {
        !self.origins().is_empty()
    }

    /// The client and the guard of one enrollment or delivery under the platform's current denied
    /// ranges; `None` while either cannot be made, which fails closed.
    pub(crate) fn guard(&self, denied: Option<Vec<String>>) -> Option<(&Egress, ProviderPolicy)> {
        Some((
            self.egress.as_deref()?,
            self.providers.policy(&denied?).ok()?,
        ))
    }
}

/// Closed application payload; no arbitrary variables, record values or provider metadata.
/// Rendered text must never be logged or generally serializable.
pub struct Payload<'a> {
    message_id: Uuid,
    title: &'a str,
    body: &'a str,
    route: &'a str,
}

impl<'a> Payload<'a> {
    /// The logical message id is reused for retries. The route is a same-app root relative path,
    /// with no scheme, authority, query, fragment, traversal or encoded separators.
    pub fn new(
        message_id: Uuid,
        title: &'a str,
        body: &'a str,
        route: &'a str,
    ) -> Result<Self, Error> {
        if message_id.is_nil()
            || !is_path(route)
            || title.is_empty()
            || title.contains(['\r', '\n'])
            || body.is_empty()
            || title.len().saturating_add(body.len()) > MAX_PLAINTEXT
        {
            return Err(Error::Payload);
        }
        let payload = Self {
            message_id,
            title,
            body,
            route,
        };
        // The escaped document is what must fit, so an oversized one is known before any key is read.
        payload.encoded()?;
        Ok(payload)
    }

    fn encoded(&self) -> Result<Vec<u8>, Error> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Document<'a> {
            message_id: Uuid,
            title: &'a str,
            body: &'a str,
            route: &'a str,
        }
        let document = Document {
            message_id: self.message_id,
            title: self.title,
            body: self.body,
            route: self.route,
        };
        let body = serde_json::to_vec(&document).map_err(|_| Error::Payload)?;
        if body.len() > MAX_PLAINTEXT {
            return Err(Error::Payload);
        }
        Ok(body)
    }
}

/// Whether `route` is a path a tap may open (R4, R14): root-relative, with no scheme, host, query,
/// fragment, dot segment or encoded character.
pub fn is_path(route: &str) -> bool {
    route.len() <= 1024
        && route.starts_with('/')
        && !route.starts_with("//")
        && route
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte))
        && route
            .split('/')
            .all(|segment| segment != "." && segment != "..")
}

/// A provider's result. A successful status is acceptance, not a browser delivery receipt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Provider accepted the notification.
    Accepted,
    /// Endpoint expired/unregistered (prune only the original registration revision).
    Gone,
    /// Retry with bounded delay and the same logical message id/topic.
    Retry(Duration),
    /// Permanent refusal; the provider's text is never returned.
    Rejected,
}

fn classify(status: StatusCode, headers: &HeaderMap, now: SystemTime) -> Outcome {
    match status.as_u16() {
        200..=202 => Outcome::Accepted,
        404 | 410 => Outcome::Gone,
        429 | 500..=599 => {
            let retry = headers
                .get(header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| {
                    v.parse::<u64>().ok().map(Duration::from_secs).or_else(|| {
                        httpdate::parse_http_date(v)
                            .ok()
                            .and_then(|time| time.duration_since(now).ok())
                    })
                })
                .unwrap_or_default()
                .min(MAX_RETRY);
            Outcome::Retry(retry)
        }
        _ => Outcome::Rejected,
    }
}

/// The exact delivery inputs returned by the audited stored device/key path and the
/// logical notification. Only the delivery worker constructs this value.
pub struct Delivery<'a> {
    /// Validated and opened revision subscription.
    pub subscription: &'a Subscription,
    /// Exact enrolled VAPID key binding.
    pub key: &'a Properties,
    /// Audited VAPID private scalar, never exposed or logged.
    pub private_key: &'a Secret<String>,
    /// The closed logical message.
    pub payload: &'a Payload<'a>,
    /// Time to live in seconds, capped by the transport.
    pub ttl: u32,
}

/// One send, after core has opened the stored subscription and its exact key (R13). This opens no
/// stored row and picks no credential from caller input.
pub async fn send(
    egress: &Egress,
    policy: &ProviderPolicy,
    delivery: Delivery<'_>,
    now: SystemTime,
) -> Result<Outcome, Error> {
    let url = policy.endpoint(delivery.subscription)?;
    let request = prepare(url, delivery, now)?;
    match egress
        .send_head(policy.addresses(), request, CONNECT_TIMEOUT, CALL_TIMEOUT)
        .await
    {
        Ok(answer) => Ok(classify(answer.status, &answer.headers, now)),
        Err(EgressError::Blocked(_)) => Err(Error::Destination),
        Err(EgressError::Timeout | EgressError::Unreachable) => Ok(Outcome::Retry(Duration::ZERO)),
        Err(_) => Ok(Outcome::Rejected),
    }
}

fn prepare(url: Url, delivery: Delivery<'_>, now: SystemTime) -> Result<Request, Error> {
    if delivery.ttl > MAX_TTL {
        return Err(Error::Payload);
    }
    let plaintext = zeroize::Zeroizing::new(delivery.payload.encoded()?);
    let encrypted = crypto::encrypt(&plaintext, delivery.subscription)?;
    let auth = crypto::vapid(
        delivery.key,
        delivery.private_key,
        &url.origin().ascii_serialization(),
        now,
    )?;
    let topic = URL_SAFE_NO_PAD.encode(delivery.payload.message_id.as_bytes());
    let topic_header = HeaderValue::try_from(topic).map_err(|_| Error::Payload)?;
    let ttl_header = HeaderValue::try_from(delivery.ttl.to_string()).map_err(|_| Error::Payload)?;
    Request::new(Method::POST, url)
        .private_path()
        .header(
            header::CONTENT_ENCODING,
            HeaderValue::from_static("aes128gcm"),
        )
        .header(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/octet-stream"),
        )
        .header(header::HeaderName::from_static("ttl"), ttl_header)
        .header(header::HeaderName::from_static("topic"), topic_header)
        .secret_header(header::AUTHORIZATION, &auth)
        .map(|r| r.body(encrypted))
        .map_err(|_| Error::Crypto)
}

#[cfg(test)]
mod tests;
