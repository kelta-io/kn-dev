//! SES bounce and complaint feedback over SNS (kn-dev spec p5/13 C14–C20, a security path):
//! `POST /{slug}/notify/ses-feedback`.
//!
//! Every check that needs no certificate runs before the certificate is fetched: the shape, the
//! tenant's topic pin, the signature version, the timestamp and the certificate URL. Every
//! refusal answers with no body. Logs and metrics carry the SNS type and the outcome, never an
//! address, a topic or a tenant.
pub mod cert_url;
pub mod signature;

use crate::{
    api::Api,
    core_client::{Reason, Suppression},
    metrics,
    settings::NotifySettings,
};
use axum::{
    body::{Body, to_bytes},
    extract::{Path, Request, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse as _, Response},
};
use futures::FutureExt as _;
use kn_egress::{Egress, Limits};
use serde_json::Value;
use signature::{CertError, Certs, Envelope, Kind};
use std::{sync::Arc, time::Duration};
use url::Url;
use uuid::Uuid;

/// The route (C13).
pub const PATH: &str = "/{slug}/notify/ses-feedback";
/// The largest body read (C14).
pub const MAX_BODY: usize = 524_288;
/// The most recipients taken from one notification (C19): a bound of the parser.
pub const MAX_RECIPIENTS: usize = 100;
/// How far ahead of this replica's clock a `Timestamp` may be (C14): clock-skew tolerance.
const FUTURE_SKEW: Duration = Duration::from_secs(300);

/// The certificate cache of `Api` (C17): fetches through kn-egress under the platform's
/// `net.egress.*` policy and `notify.feedback.ses.cert-timeout-ms`, no redirect, at most
/// [`signature::MAX_CERT_BYTES`].
pub fn certs(egress: Option<Arc<Egress>>, settings: NotifySettings) -> Certs {
    Certs::new(Arc::new(move |url: Url| {
        let egress = egress.clone();
        let values = settings.platform();
        async move {
            let egress = egress?;
            let policy = values.egress_policy()?;
            let timeout = values.feedback_cert_timeout();
            let answer = egress
                .send(
                    &policy,
                    kn_egress::Request::get(url),
                    Limits {
                        connect: timeout,
                        total: timeout,
                        max_body: signature::MAX_CERT_BYTES,
                    },
                )
                .await
                .ok()?;
            answer.status.is_success().then(|| answer.body.to_vec())
        }
        .boxed()
    }))
}

/// A bodiless answer.
fn answer(status: StatusCode) -> Response {
    let mut response = (status, Body::empty()).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if status == StatusCode::SERVICE_UNAVAILABLE {
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
    }
    response
}

/// Why a message is refused or how it ended (the metric's `outcome`, C22).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Suppressed,
    Ignored,
    Confirmed,
    RefusedTopic,
    RefusedSignature,
    RefusedCert,
    Stale,
    Invalid,
    Unavailable,
    TooLarge,
}
impl Outcome {
    fn label(self) -> &'static str {
        match self {
            Self::Suppressed => "suppressed",
            Self::Ignored => "ignored",
            Self::Confirmed => "confirmed",
            Self::RefusedTopic => "refused_topic",
            Self::RefusedSignature => "refused_signature",
            Self::RefusedCert => "refused_cert",
            Self::Stale => "stale",
            Self::Invalid => "invalid",
            Self::Unavailable => "unavailable",
            Self::TooLarge => "too_large",
        }
    }
    fn status(self) -> StatusCode {
        match self {
            Self::Suppressed | Self::Ignored | Self::Confirmed => StatusCode::OK,
            Self::RefusedTopic | Self::RefusedSignature | Self::RefusedCert | Self::Stale => {
                StatusCode::FORBIDDEN
            }
            Self::Invalid => StatusCode::BAD_REQUEST,
            Self::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
            Self::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
        }
    }
}

/// `POST /{slug}/notify/ses-feedback` (C14).
pub async fn ses_feedback(
    State(api): State<Arc<Api>>,
    Path(slug): Path<String>,
    request: Request,
) -> Response {
    let (parts, body) = request.into_parts();
    // The edge's `tid`-only assertion (C13): the tenant comes from the edge, never the body.
    let Ok(assertion) = api
        .verifier
        .verify(&parts.headers, &parts.method, &parts.uri)
    else {
        return answer(StatusCode::UNAUTHORIZED);
    };
    if !api.admitted() {
        return answer(StatusCode::SERVICE_UNAVAILABLE);
    }
    let (kind, outcome) = match handle(&api, &slug, assertion.tenant, body).await {
        Ok(done) => done,
        Err(refused) => refused,
    };
    metrics::feedback(kind.map_or("unknown", Kind::label), outcome.label());
    answer(outcome.status())
}

type Step<T> = Result<T, (Option<Kind>, Outcome)>;

async fn handle(api: &Api, slug: &str, tenant: Uuid, body: Body) -> Step<(Option<Kind>, Outcome)> {
    let Ok(body) = to_bytes(body, MAX_BODY).await else {
        return Err((None, Outcome::TooLarge));
    };
    let tenant = match api.active_tenant(tenant, slug).await {
        Ok(Some(tenant)) => tenant,
        Ok(None) => return Err((None, Outcome::RefusedTopic)),
        Err(()) => return Err((None, Outcome::Unavailable)),
    };
    let values = api
        .tenant_values(tenant)
        .await
        .map_err(|()| (None, Outcome::Unavailable))?;
    // (1) The shape.
    let envelope = Envelope::parse(&body).ok_or((None, Outcome::Invalid))?;
    let kind = Some(envelope.kind);
    // (2) The topic pin (C15): an empty list refuses every message.
    if !values.feedback_topics().contains(&envelope.topic_arn) {
        return Err((kind, Outcome::RefusedTopic));
    }
    // (3) The signature version.
    let version = match envelope.signature_version.as_str() {
        "1" => 1,
        "2" => 2,
        _ => return Err((kind, Outcome::RefusedSignature)),
    };
    if version < values.feedback_min_signature_version() {
        return Err((kind, Outcome::RefusedSignature));
    }
    // (4) The timestamp.
    if !fresh(
        &envelope.timestamp,
        values.feedback_max_age(),
        jiff::Timestamp::now(),
    ) {
        return Err((kind, Outcome::Stale));
    }
    // (5) The certificate URL (C16).
    let hosts = values.feedback_cert_hosts();
    let url = cert_url::cert_url(&envelope.signing_cert_url, &hosts)
        .ok_or((kind, Outcome::RefusedCert))?;
    // (6) The signature (C17).
    let subjects = values.feedback_cert_subjects();
    let anchors = api.roots.store().roots.clone();
    let check: signature::Check = Arc::new(move |pem: &[u8]| {
        signature::check_certificate(pem, &anchors, &subjects, rustls_pki_types::UnixTime::now())
    });
    let cert = match api
        .certs
        .get(&url, values.feedback_cert_cache(), check)
        .await
    {
        Ok(cert) => cert,
        Err(CertError::Refused) => return Err((kind, Outcome::RefusedCert)),
        Err(CertError::Busy) => return Err((kind, Outcome::Unavailable)),
    };
    if !signature::verify(
        &cert,
        &envelope.signature_version,
        envelope.string_to_sign().as_bytes(),
        &envelope.signature,
    ) {
        return Err((kind, Outcome::RefusedSignature));
    }
    // (7) By type.
    let outcome = match envelope.kind {
        Kind::SubscriptionConfirmation => confirm(api, &envelope, &hosts, &values).await,
        // An operator's unsubscribe stays (C18): logged, never acted on.
        Kind::UnsubscribeConfirmation => {
            tracing::info!("an SNS unsubscribe confirmation was received and not acted on");
            Outcome::Ignored
        }
        Kind::Notification => notification(api, tenant, &envelope.message, &values).await,
    };
    Ok((kind, outcome))
}

/// C14 (4): RFC 3339, at most `max_age` old and at most [`FUTURE_SKEW`] ahead of `now`.
fn fresh(timestamp: &str, max_age: Duration, now: jiff::Timestamp) -> bool {
    let Ok(at) = timestamp.parse::<jiff::Timestamp>() else {
        return false;
    };
    let age = now.duration_since(at);
    let max_age = jiff::SignedDuration::try_from(max_age).unwrap_or(jiff::SignedDuration::MAX);
    let skew = jiff::SignedDuration::try_from(FUTURE_SKEW).unwrap_or(jiff::SignedDuration::ZERO);
    age <= max_age && -age <= skew
}

/// C18: a `SubscribeURL` of a listed host, `Action=ConfirmSubscription` and this topic, fetched
/// once through kn-egress with the certificate deadline.
async fn confirm(
    api: &Api,
    envelope: &Envelope,
    hosts: &[String],
    values: &crate::settings::Values,
) -> Outcome {
    let Some(url) = subscribe_url(envelope, hosts) else {
        return Outcome::RefusedCert;
    };
    let (Some(egress), Some(policy)) = (api.egress.as_ref(), values.egress_policy()) else {
        return Outcome::Unavailable;
    };
    let timeout = values.feedback_cert_timeout();
    match egress
        .send(
            &policy,
            kn_egress::Request::get(url),
            Limits {
                connect: timeout,
                total: timeout,
                max_body: signature::MAX_CERT_BYTES,
            },
        )
        .await
    {
        Ok(answer) if answer.status.is_success() => Outcome::Confirmed,
        _ => Outcome::Unavailable,
    }
}

/// The checked `SubscribeURL` of a confirmation (C18), else `None`.
fn subscribe_url(envelope: &Envelope, hosts: &[String]) -> Option<Url> {
    let url = Url::parse(envelope.subscribe_url.as_deref()?).ok()?;
    if !cert_url::host_allowed(&url, hosts) || url.fragment().is_some() {
        return None;
    }
    let mut action = None;
    let mut topic = None;
    for (name, value) in url.query_pairs() {
        match name.as_ref() {
            "Action" if action.is_none() => action = Some(value.into_owned()),
            "TopicArn" if topic.is_none() => topic = Some(value.into_owned()),
            "Action" | "TopicArn" => return None,
            _ => {}
        }
    }
    (action.as_deref() == Some("ConfirmSubscription")
        && topic.as_deref() == Some(envelope.topic_arn.as_str()))
    .then_some(url)
}

/// What a notification suppresses (C19). No Debug: it holds addresses.
pub(crate) struct Feedback {
    pub(crate) reason: Reason,
    pub(crate) recipients: Vec<String>,
    pub(crate) feedback_id: Option<String>,
    pub(crate) detail: Option<String>,
}

/// C19: the event of a notification's `Message`. `Err` when it is not JSON; `Ok(None)` for every
/// event that suppresses nothing.
pub(crate) fn parse_event(message: &str) -> Result<Option<Feedback>, ()> {
    let event: Value = serde_json::from_str(message).map_err(|_| ())?;
    let text = |value: &Value| value.as_str().map(str::to_owned);
    let kind = event
        .get("notificationType")
        .or_else(|| event.get("eventType"))
        .and_then(Value::as_str);
    let (reason, section, list, detail) = match kind {
        Some("Bounce") => {
            if event["bounce"]["bounceType"].as_str() != Some("Permanent") {
                return Ok(None);
            }
            (
                Reason::Bounce,
                "bounce",
                "bouncedRecipients",
                "bounceSubType",
            )
        }
        Some("Complaint") => {
            if event["complaint"]["complaintFeedbackType"].as_str() == Some("not-spam") {
                return Ok(None);
            }
            (
                Reason::Complaint,
                "complaint",
                "complainedRecipients",
                "complaintFeedbackType",
            )
        }
        _ => return Ok(None),
    };
    let section = &event[section];
    let recipients = section[list]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .take(MAX_RECIPIENTS)
        .filter_map(|recipient| recipient["emailAddress"].as_str())
        .filter(|address| crate::smtp::address(address).is_some())
        .map(str::to_ascii_lowercase)
        .collect();
    let bounded = |value: Option<String>, max: usize| {
        value.filter(|value| !value.is_empty() && value.chars().count() <= max)
    };
    Ok(Some(Feedback {
        reason,
        recipients,
        feedback_id: bounded(text(&section["feedbackId"]), 200),
        detail: bounded(text(&section[detail]), 100),
    }))
}

/// C19: each recipient upserted in the route's tenant (C5).
async fn notification(
    api: &Api,
    tenant: Uuid,
    message: &str,
    values: &crate::settings::Values,
) -> Outcome {
    let feedback = match parse_event(message) {
        Ok(Some(feedback)) => feedback,
        Ok(None) => return Outcome::Ignored,
        Err(()) => return Outcome::Invalid,
    };
    if feedback.recipients.is_empty() {
        return Outcome::Ignored;
    }
    for address in &feedback.recipients {
        let entry = Suppression {
            address,
            reason: feedback.reason,
            message: None,
            feedback_id: feedback.feedback_id.as_deref(),
            detail: feedback.detail.as_deref(),
        };
        match api
            .core()
            .suppress(tenant, &entry, values.core_timeout())
            .await
        {
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => return Outcome::Unavailable,
        }
    }
    tracing::info!(
        recipients = feedback.recipients.len(),
        "SES feedback suppressed its recipients"
    );
    Outcome::Suppressed
}

#[cfg(test)]
mod tests;
