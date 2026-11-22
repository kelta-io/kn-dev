//! SES bounce and complaint feedback over SNS (kn-dev spec p5/13 C14–C20, a security path):
//! `POST /{slug}/notify/ses-feedback`.
//!
//! The verifier is kn-sdk-rust's `kn-sns` (kn-dev spec p6/05 C17, C18): every check that needs no
//! certificate runs before the certificate is fetched: the shape, the tenant's topic pin, the
//! signature version, the timestamp and the certificate URL. This module builds its `Policy`
//! from the tenant's settings per request, with the tenant as the fetch scope. Every refusal
//! answers with no body. Logs and metrics carry the SNS type and the outcome, never an
//! address, a topic or a tenant.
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
use kn_sns::{Envelope, Kind, Policy, Refusal};
use serde_json::Value;
use std::sync::Arc;
use url::Url;
use uuid::Uuid;

/// The route (C13).
pub const PATH: &str = "/{slug}/notify/ses-feedback";
/// The largest body read (C14).
pub const MAX_BODY: usize = 524_288;
/// The most recipients taken from one notification (C19): a bound of the parser.
pub const MAX_RECIPIENTS: usize = 100;
/// The SNS verifier of `Api` (C17): trusts `roots`, fetches through kn-egress under the
/// platform's `net.egress.*` policy and `notify.feedback.ses.cert-timeout-ms`, no redirect, at
/// most [`kn_sns::MAX_CERT_BYTES`].
pub fn verifier(
    roots: &crate::tls::Roots,
    egress: Option<Arc<Egress>>,
    settings: NotifySettings,
) -> kn_sns::Verifier {
    let anchors = roots.store().roots.clone();
    kn_sns::Verifier::new(
        anchors,
        Arc::new(move |url: Url| {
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
                            max_body: kn_sns::MAX_CERT_BYTES,
                        },
                    )
                    .await
                    .ok()?;
                answer.status.is_success().then(|| answer.body.to_vec())
            }
            .boxed()
        }),
    )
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
    // C14 steps 1-6 (kn-sns), with the tenant's policy; the kind is known once the shape parsed.
    let hosts = values.feedback_cert_hosts();
    let policy = Policy {
        scope: tenant.to_string(),
        topics: values.feedback_topics(),
        min_signature_version: values.feedback_min_signature_version(),
        max_age: values.feedback_max_age(),
        cert_hosts: hosts.clone(),
        cert_subjects: values.feedback_cert_subjects(),
        cert_cache: values.feedback_cert_cache(),
    };
    let envelope = match api.sns.verify(&policy, &body).await {
        Ok(verified) => verified.envelope,
        Err(refusal) => {
            let kind = Envelope::parse(&body).map(|envelope| envelope.kind);
            return Err((kind, refused(refusal)));
        }
    };
    let kind = Some(envelope.kind);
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

/// The outcome of a kn-sns refusal (C22's labels, unchanged by the move).
fn refused(refusal: Refusal) -> Outcome {
    match refusal {
        Refusal::Invalid => Outcome::Invalid,
        Refusal::Topic => Outcome::RefusedTopic,
        Refusal::Signature => Outcome::RefusedSignature,
        Refusal::Stale => Outcome::Stale,
        Refusal::Cert => Outcome::RefusedCert,
        Refusal::Busy => Outcome::Unavailable,
    }
}

/// C18: a `SubscribeURL` of a listed host, `Action=ConfirmSubscription` and this topic, fetched
/// once through kn-egress with the certificate deadline.
async fn confirm(
    api: &Api,
    envelope: &Envelope,
    hosts: &[String],
    values: &crate::settings::Values,
) -> Outcome {
    let Some(url) = kn_sns::subscribe_url(envelope, hosts) else {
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
                max_body: kn_sns::MAX_CERT_BYTES,
            },
        )
        .await
    {
        Ok(answer) if answer.status.is_success() => Outcome::Confirmed,
        _ => Outcome::Unavailable,
    }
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
