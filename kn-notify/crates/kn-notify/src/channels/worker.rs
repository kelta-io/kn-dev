//! Delivery of a `channel_message` through a connector provider (kn-dev spec p10/13 R4-R8, R26,
//! R55): the durable consumer `kn-notify-channels`, one message at a time per free slot, under
//! mail's lease, fence and backoff rules (`notify.delivery.*`).
//!
//! An attempt claims the row, chooses the first provider whose breaker is closed, takes a token
//! of the provider's own pace (over it, the attempt is released and **no attempt is spent**), renders the
//! provider's `mapping` into the operation's input and calls the connector through core's
//! `POST /internal/notify/connector-calls` with the delivery id as the idempotency key. A
//! recipient's refusal is terminal and never fails over; a provider's failure counts against its
//! breaker and the **next** attempt tries the next provider.

use std::sync::Arc;
use std::time::{Duration, Instant};

use async_nats::jetstream::{self, AckKind, Message};
use futures::StreamExt as _;
use kn_db::Db;
use serde_json::{Map, Value, json};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use super::pace::{Pace, Take};
use super::provider::{Breakers, Outcome, choose};
use super::{Config, Kind, Provider, store};
use crate::settings::NotifySettings;
use crate::{core_client, queue, template};

/// The span of one attempt.
pub const DELIVERY_SPAN: &str = "kn.notify.channel";

/// Static task failures; no payload, address or provider answer.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The broker failed; nothing uncommitted is acknowledged.
    #[error("Channel delivery broker unavailable")]
    Broker,
    /// Tenant settings could not be loaded.
    #[error("Channel delivery settings unavailable")]
    Settings,
    /// The claim or outcome could not commit.
    #[error("Channel delivery persistence unavailable")]
    Storage,
    /// A child task failed.
    #[error("Channel delivery task failed")]
    Task,
}

/// How a connector answer ends an attempt (R5).
pub fn classify(answer: &core_client::ConnectorAnswer) -> Outcome {
    use core_client::ConnectorAnswer::{Done, Refused};
    match answer {
        Done { status, error } => match (status.as_str(), error.as_deref()) {
            ("SUCCEEDED" | "PENDING", _) => Outcome::Accepted,
            (_, Some(name)) => {
                let name = name.to_ascii_lowercase();
                if name.contains("rejected")
                    || name.contains("inputinvalid")
                    || name.contains("input")
                {
                    Outcome::RecipientRejected
                } else {
                    Outcome::ProviderFailure
                }
            }
            _ => Outcome::ProviderFailure,
        },
        // A `400` is the input failing the operation's schema (an address the vendor cannot take).
        Refused(400) => Outcome::RecipientRejected,
        Refused(_) => Outcome::ProviderFailure,
    }
}

/// Renders a provider's `mapping` (R6): every string member is a `kn-template` over the delivery's
/// `text`, `title`, `body`, `to` and `address` (and nothing else), nested members too.
pub fn render_mapping(
    mapping: &Map<String, Value>,
    variables: &Value,
    limits: kn_template::Limits,
) -> Option<Value> {
    let brand = template::Brand::default();
    let context = template::PartContext {
        tenant_name: "",
        tenant_slug: "",
        tenant_brand: &brand,
        tenant_app_url: "",
        variables,
    };
    fn walk(
        value: &Value,
        context: &template::PartContext<'_>,
        limits: kn_template::Limits,
    ) -> Option<Value> {
        Some(match value {
            Value::String(source) => Value::String(
                template::render_channel_part(source, context, limits)
                    .ok()?
                    .expose()
                    .clone(),
            ),
            Value::Array(items) => Value::Array(
                items
                    .iter()
                    .map(|item| walk(item, context, limits))
                    .collect::<Option<_>>()?,
            ),
            Value::Object(members) => Value::Object(
                members
                    .iter()
                    .map(|(name, member)| Some((name.clone(), walk(member, context, limits)?)))
                    .collect::<Option<_>>()?,
            ),
            other => other.clone(),
        })
    }
    mapping
        .iter()
        .map(|(name, value)| Some((name.clone(), walk(value, &context, limits)?)))
        .collect::<Option<Map<_, _>>>()
        .map(Value::Object)
}

/// The variables a mapping sees: the rendered parts, and where the message goes.
pub fn mapping_variables(payload: &Value) -> Value {
    let parts = payload
        .get("parts")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut variables = parts;
    let to = payload.get("to").and_then(Value::as_str).map(str::to_owned);
    let target_address = payload
        .get("address")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if let Some(to) = to.or(target_address) {
        variables.insert("to".to_owned(), json!(to));
        variables.insert("address".to_owned(), json!(to));
    }
    Value::Object(variables)
}

/// The worker's dependencies.
#[derive(Clone)]
pub struct Worker {
    db: Db,
    js: jetstream::Context,
    settings: NotifySettings,
    core: core_client::Client,
    breakers: Arc<Breakers>,
    pace: Arc<Pace>,
}

impl Worker {
    /// The worker.
    pub fn new(
        db: Db,
        js: jetstream::Context,
        settings: NotifySettings,
        core: core_client::Client,
    ) -> Self {
        Self {
            db,
            js,
            settings,
            core,
            breakers: Arc::new(Breakers::default()),
            pace: Arc::new(Pace::default()),
        }
    }

    /// The background task.
    pub fn task(&self) -> kn_service::BackgroundTask {
        let worker = self.clone();
        kn_service::BackgroundTask::critical("notify channel delivery", move |cancel| {
            let worker = worker.clone();
            async move {
                worker
                    .run(cancel)
                    .await
                    .map_err(|error| Box::new(error) as kn_service::BoxError)
            }
        })
    }

    /// Fetches one message per free slot until cancelled, then drains.
    pub async fn run(&self, cancel: CancellationToken) -> Result<(), Error> {
        let mut lease = self.settings.platform().lease();
        let mut consumer = None;
        let mut jobs = JoinSet::new();
        while !cancel.is_cancelled() {
            while jobs.len() >= self.settings.platform().concurrency() {
                tokio::select! {_ = cancel.cancelled() => break, done = jobs.join_next() => finish(done)?}
            }
            if cancel.is_cancelled() {
                break;
            }
            while let Some(done) = jobs.try_join_next() {
                finish(Some(done))?;
            }
            let current = self.settings.platform().lease();
            if current != lease {
                consumer = None;
                lease = current;
            }
            let Some(ready) = consumer.as_ref() else {
                match queue::channel_consumer(&self.js, lease).await {
                    Ok(made) => consumer = Some(made),
                    Err(_) => {
                        if !broker_down(&cancel).await {
                            break;
                        }
                    }
                }
                continue;
            };
            let fetched = tokio::select! {_ = cancel.cancelled() => break, batch = ready.fetch().max_messages(1).expires(Duration::from_secs(1)).messages() => batch};
            let Ok(mut batch) = fetched else {
                consumer = None;
                if !broker_down(&cancel).await {
                    break;
                }
                continue;
            };
            let message =
                tokio::select! {_ = cancel.cancelled() => break, message = batch.next() => message};
            let Some(message) = message else { continue };
            let Ok(message) = message else {
                consumer = None;
                if !broker_down(&cancel).await {
                    break;
                }
                continue;
            };
            let worker = self.clone();
            let span = tracing::info_span!(parent: None, DELIVERY_SPAN);
            jobs.spawn(tracing::Instrument::instrument(
                async move { worker.deliver(message).await },
                span,
            ));
        }
        while let Some(done) = jobs.join_next().await {
            finish(Some(done))?;
        }
        Ok(())
    }

    async fn deliver(&self, message: Message) -> Result<(), Error> {
        let get = |name: &str| {
            message
                .headers
                .as_ref()
                .and_then(|headers| headers.get(name))
                .map(|value| value.as_str())
        };
        let (header, node) = (
            get(kn_nats::headers::TENANT_ID),
            get(kn_nats::headers::ORG_NODE_ID),
        );
        let Some((tenant, queued)) =
            queue::decode_channel(message.subject.as_str(), header, node, &message.payload)
        else {
            crate::metrics::discarded();
            return message.double_ack().await.map_err(|_| Error::Broker);
        };
        kn_telemetry::tenant::record(&tracing::Span::current(), tenant.as_uuid());
        let values = self
            .settings
            .tenant(tenant)
            .await
            .map_err(|_| Error::Settings)?;
        let scope = crate::store::scope(tenant);
        let mut tx = self
            .db
            .begin_tenant(
                &scope,
                kn_db::NodeBinding::root("kn-notify:channels/worker"),
            )
            .await
            .map_err(|_| Error::Storage)?;
        let claim = store::claim(
            &mut tx,
            queued.delivery_id,
            values.lease(),
            values.max_attempts(),
        )
        .await
        .map_err(|_| Error::Storage)?;
        let attempt = match claim {
            store::Claim::Send(attempt) => {
                let config = Config::load(&mut tx).await.map_err(|_| Error::Storage)?;
                tx.commit().await.map_err(|_| Error::Storage)?;
                (attempt, config)
            }
            other => {
                tx.commit().await.map_err(|_| Error::Storage)?;
                return match other {
                    store::Claim::Defer(delay) => nak(&message, delay).await,
                    _ => message.double_ack().await.map_err(|_| Error::Broker),
                };
            }
        };
        let (attempt, config) = attempt;
        let decision = self
            .attempt(tenant.as_uuid(), &attempt, &config, &values)
            .await;
        let mut tx = self
            .db
            .begin_tenant(
                &scope,
                kn_db::NodeBinding::root("kn-notify:channels/worker"),
            )
            .await
            .map_err(|_| Error::Storage)?;
        let settled = match decision {
            Decision::Sent(provider) => store::sent(&mut tx, attempt.id, attempt.fence, &provider)
                .await
                .map_err(|_| Error::Storage)?
                .then_some(None),
            Decision::Fail(terminal) => store::failed(
                &mut tx,
                attempt.id,
                attempt.fence,
                terminal,
                values.max_attempts(),
                values.backoff(),
            )
            .await
            .map_err(|_| Error::Storage)?
            .map(|after| match after {
                store::After::Retry(delay) => Some(delay),
                store::After::Failed(_) => None,
            }),
            Decision::Release(delay) => store::release(&mut tx, attempt.id, attempt.fence, delay)
                .await
                .map_err(|_| Error::Storage)?
                .then_some(Some(delay)),
        };
        tx.commit().await.map_err(|_| Error::Storage)?;
        match settled {
            Some(Some(delay)) => nak(&message, delay).await,
            Some(None) => message.double_ack().await.map_err(|_| Error::Broker),
            None => nak(&message, Duration::from_secs(1)).await,
        }
    }

    async fn attempt(
        &self,
        tenant: uuid::Uuid,
        attempt: &store::Attempt,
        config: &Config,
        values: &crate::settings::Values,
    ) -> Decision {
        let now = Instant::now();
        let settings = values.breaker();
        let Some(provider) = choose(
            config,
            &attempt.channel,
            tenant,
            &self.breakers,
            settings,
            now,
        ) else {
            // No provider row is final; every breaker open is a wait that spends nothing (R7).
            return if config.providers_of(&attempt.channel).is_empty() {
                Decision::Fail(Some("NO_PROVIDER_ROW"))
            } else {
                Decision::Release(settings.open_for.min(Duration::from_secs(30)))
            };
        };
        let Provider {
            kind:
                Kind::Connector {
                    connector,
                    operation,
                    mapping,
                },
            ..
        } = provider
        else {
            return Decision::Fail(Some("NO_PROVIDER_ROW"));
        };
        if !super::mapping_holds_no_secret_member(mapping) {
            return Decision::Fail(Some("NO_PROVIDER_ROW"));
        }
        if let Take::Wait(delay) =
            self.pace
                .take(tenant, &provider.name, provider.max_per_minute, now)
        {
            return Decision::Release(delay);
        }
        let limits = kn_template::Limits {
            fuel: values.fuel(),
            max_bytes: values.part_bytes(),
        };
        let Some(input) = render_mapping(mapping, &mapping_variables(&attempt.payload), limits)
        else {
            return Decision::Fail(Some("NO_PROVIDER_ROW"));
        };
        let id = attempt.id.to_string();
        let answer = self
            .core
            .connector_call(
                tenant,
                &core_client::ConnectorCall {
                    connector,
                    operation,
                    input: &input,
                    idempotency_key: &id,
                },
                values.core_timeout().max(Duration::from_secs(1)),
            )
            .await;
        let outcome = match &answer {
            Ok(answer) => classify(answer),
            Err(_) => Outcome::ProviderFailure,
        };
        self.breakers
            .record(tenant, &provider.name, outcome, settings, Instant::now());
        crate::metrics::provider_call(&attempt.channel, "connector", outcome);
        match outcome {
            Outcome::Accepted => Decision::Sent(provider.name.clone()),
            Outcome::RecipientRejected => Decision::Fail(outcome.terminal_code()),
            Outcome::ProviderFailure => Decision::Fail(None),
        }
    }
}

/// What one attempt decided.
enum Decision {
    /// A provider accepted it.
    Sent(String),
    /// Failed: terminal with a code, or retried when `None`.
    Fail(Option<&'static str>),
    /// Over the pace or every breaker open: back to the queue, no attempt spent.
    Release(Duration),
}

async fn broker_down(cancel: &CancellationToken) -> bool {
    crate::metrics::broker_unavailable("fetch");
    tokio::select! {
        _ = cancel.cancelled() => false,
        _ = tokio::time::sleep(Duration::from_secs(1)) => true,
    }
}

fn finish(done: Option<Result<Result<(), Error>, tokio::task::JoinError>>) -> Result<(), Error> {
    match done {
        Some(Ok(Err(Error::Broker))) => {
            crate::metrics::broker_unavailable("ack");
            Ok(())
        }
        Some(Ok(result)) => result,
        Some(Err(_)) => Err(Error::Task),
        None => Ok(()),
    }
}

async fn nak(message: &Message, delay: Duration) -> Result<(), Error> {
    message
        .ack_with(AckKind::Nak(Some(delay.max(Duration::from_millis(1)))))
        .await
        .map_err(|_| Error::Broker)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use core_client::ConnectorAnswer::{Done, Refused};

    fn done(status: &str, error: Option<&str>) -> core_client::ConnectorAnswer {
        Done {
            status: status.to_owned(),
            error: error.map(str::to_owned),
        }
    }

    /// R5: acceptance, the recipient's refusal and the provider's failure are told apart.
    #[test]
    fn answers_are_classified_by_who_is_to_blame() {
        assert_eq!(classify(&done("SUCCEEDED", None)), Outcome::Accepted);
        assert_eq!(classify(&done("PENDING", None)), Outcome::Accepted);
        assert_eq!(
            classify(&done("FAILED", Some("Connector.Rejected"))),
            Outcome::RecipientRejected
        );
        assert_eq!(
            classify(&done("FAILED", Some("Connector.InputInvalid"))),
            Outcome::RecipientRejected
        );
        for name in [
            "Connector.ServerError",
            "Connector.Unreachable",
            "Connector.Timeout",
            "Connector.Unavailable",
            "Connector.RateLimited",
            "Connector.CredentialUnavailable",
        ] {
            assert_eq!(
                classify(&done("FAILED", Some(name))),
                Outcome::ProviderFailure,
                "{name}"
            );
        }
        assert_eq!(classify(&done("UNKNOWN", None)), Outcome::ProviderFailure);
        assert_eq!(classify(&Refused(400)), Outcome::RecipientRejected);
        for status in [401, 403, 404, 409, 429, 500, 503] {
            assert_eq!(
                classify(&Refused(status)),
                Outcome::ProviderFailure,
                "{status}"
            );
        }
    }

    /// R6: the mapping is rendered over the parts and the address, nested members too; a member
    /// that is not a template string passes through; a bad template fails the whole mapping.
    #[test]
    fn the_mapping_is_rendered_over_the_parts_and_the_address() {
        let payload = json!({"parts": {"text": "Hello"}, "to": "+15551234567"});
        let mapping = json!({"body": "{{ text }}!", "to": "{{ to }}", "meta": {"n": 3, "who": ["{{ address }}"]}});
        let limits = kn_template::Limits {
            fuel: 10_000,
            max_bytes: 4096,
        };
        let input = render_mapping(
            mapping.as_object().unwrap(),
            &mapping_variables(&payload),
            limits,
        )
        .unwrap();
        assert_eq!(
            input,
            json!({"body": "Hello!", "to": "+15551234567", "meta": {"n": 3, "who": ["+15551234567"]}})
        );
        let bad = json!({"body": "{{ "});
        assert!(
            render_mapping(
                bad.as_object().unwrap(),
                &mapping_variables(&payload),
                limits
            )
            .is_none()
        );
        // A chat target's address is `address` and `to` too.
        let chat = json!({"parts": {"text": "Hi"}, "address": "#ops"});
        assert_eq!(mapping_variables(&chat)["to"], "#ops");
    }
}
