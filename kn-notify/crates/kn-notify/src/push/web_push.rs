//! P6.14 R2/R4/R5: closed browser payload and provider transport boundary. No public enrollment
//! or delivery worker is wired to this module until the full provider/application review passes.
mod crypto;

use std::time::{Duration, SystemTime};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use core_vault::web_push::{Properties, Subscription};
use kn_config::Secret;
use kn_egress::{Egress, EgressError, Policy, Request};
use reqwest::{
    Method, StatusCode,
    header::{self, HeaderMap, HeaderValue},
};
use serde::Serialize;
use url::Url;
use uuid::Uuid;

// The approved production provider set is intentionally empty pending independent review.
// An exact origin will be added here only after approval and provider evidence. Never accept a
// provider list from a tenant, an enrollment request or net.egress.allowed-hosts.
const PROVIDERS: &[&str] = &[];
const DENIED: &[&str] = &[
    "0.0.0.0/8",
    "10.0.0.0/8",
    "100.64.0.0/10",
    "127.0.0.0/8",
    "169.254.0.0/16",
    "172.16.0.0/12",
    "192.0.0.0/24",
    "192.0.2.0/24",
    "192.168.0.0/16",
    "192.88.99.0/24",
    "198.18.0.0/15",
    "198.51.100.0/24",
    "203.0.113.0/24",
    "224.0.0.0/4",
    "240.0.0.0/4",
    "::/128",
    "::1/128",
    "100::/64",
    "2001:db8::/32",
    "fc00::/7",
    "fe80::/10",
    "fec0::/10",
    "ff00::/8",
];
const MAX_PLAINTEXT: usize = 3993;
const MAX_TTL: u32 = 86_400;
const MAX_RETRY: Duration = Duration::from_secs(3600);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const CALL_TIMEOUT: Duration = Duration::from_secs(15);

/// Static refusal codes. No endpoint, subscription, token, response or key enters an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// Unapproved provider or forbidden DNS result.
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

/// Transport's immutable approved origin set and fail-closed address policy. The mandatory
/// reserved/private range set cannot be overridden by configuration; platform ranges can only
/// enlarge it. No allowed-host exemption is ever supplied to kn-egress.
pub struct ProviderPolicy {
    origins: Vec<String>,
    addresses: Policy,
}

impl ProviderPolicy {
    /// Construct the platform-owned policy. Until providers are reviewed this rejects all enrollment.
    pub fn production(platform_denied: &[String]) -> Result<Self, Error> {
        Self::new(PROVIDERS, platform_denied)
    }

    fn new(origins: &[&str], platform_denied: &[String]) -> Result<Self, Error> {
        if !origins
            .iter()
            .all(|value| core_vault::web_push::origin(value))
        {
            return Err(Error::Destination);
        }
        let denied: Vec<&str> = DENIED
            .iter()
            .copied()
            .chain(platform_denied.iter().map(String::as_str))
            .collect();
        let addresses =
            Policy::new(&[443], &[] as &[&str], &denied).map_err(|_| Error::Unavailable)?;
        Ok(Self {
            origins: origins.iter().map(|s| (*s).to_owned()).collect(),
            addresses,
        })
    }

    /// The exact list to revalidate a protected subscription while opening its stored envelope.
    pub fn origins(&self) -> &[String] {
        &self.origins
    }

    fn endpoint(&self, subscription: &Subscription) -> Result<Url, Error> {
        let url = Url::parse(subscription.endpoint().expose()).map_err(|_| Error::Destination)?;
        if !self.origins.contains(&url.origin().ascii_serialization()) {
            return Err(Error::Destination);
        }
        Ok(url)
    }

    /// Validate the complete browser subscription and its DNS addresses before enrollment.
    /// No HTTP call is made. Delivery must repeat the guarded lookup and pin its own addresses.
    pub async fn enrollment(
        &self,
        egress: &Egress,
        endpoint: String,
        p256dh: String,
        auth: String,
    ) -> Result<Subscription, Error> {
        let subscription = Subscription::checked(endpoint, p256dh, auth, &self.origins)
            .ok_or(Error::Destination)?;
        let url = self.endpoint(&subscription)?;
        egress
            .validate_destination(&self.addresses, &url, CONNECT_TIMEOUT)
            .await
            .map_err(|error| match error {
                EgressError::Blocked(_) => Error::Destination,
                _ => Error::Unavailable,
            })?;
        Ok(subscription)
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
            || !safe_route(route)
            || title.is_empty()
            || title.contains(['\r', '\n'])
            || body.is_empty()
            || title.len().saturating_add(body.len()) > MAX_PLAINTEXT
        {
            return Err(Error::Payload);
        }
        Ok(Self {
            message_id,
            title,
            body,
            route,
        })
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

fn safe_route(route: &str) -> bool {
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
/// logical notification. Only the eventual internal worker constructs this value.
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

/// Delivery after exact stored key binding and subscription have been verified by Core. This
/// does not itself open a stored row or pick a VAPID credential from caller input. Dispatch
/// remains unwired pending reviewed provider origins, audited opening and worker delivery fencing.
pub async fn send(
    egress: &Egress,
    policy: &ProviderPolicy,
    delivery: Delivery<'_>,
    now: SystemTime,
) -> Result<Outcome, Error> {
    let url = policy.endpoint(delivery.subscription)?;
    let request = prepare(url, delivery, now)?;
    match egress
        .send_head(&policy.addresses, request, CONNECT_TIMEOUT, CALL_TIMEOUT)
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
