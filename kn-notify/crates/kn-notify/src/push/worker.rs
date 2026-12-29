//! Push delivery (kn-dev spec p8/02 R52): the durable consumer `kn-notify-push`, one message at a
//! time per free slot, under mail's lease, fence and backoff rules (`notify.delivery.*`). An
//! attempt reads the recipient's devices, the app's key per app id and sends one APNs request per
//! device. It is `SENT` when a device accepted it or the recipient has none, retried when APNs or
//! the vault failed for every device, else `FAILED`. A device APNs calls gone is deleted.
//!
//! Browsers are sent to beside native devices in the same attempt (kn-dev spec p6/14 R11): core
//! opens each one (R13), and a push service's `404` or `410` deletes only the enrollment sent to.
use super::{apns, fcm, payload, store, web_push};
use crate::{core_client, queue, settings::NotifySettings};
use async_nats::jetstream::{self, AckKind, Message};
use futures::StreamExt as _;
use kn_config::Secret;
use kn_db::Db;
use std::collections::HashMap;
use std::time::Duration;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

/// The span of one push attempt.
pub const DELIVERY_SPAN: &str = "kn.notify.push";

/// Static task failures; no payload, token or APNs answer.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The broker failed; nothing uncommitted is acknowledged.
    #[error("Push delivery broker unavailable")]
    Broker,
    /// Tenant settings could not be loaded.
    #[error("Push delivery settings unavailable")]
    Settings,
    /// The claim or outcome could not commit.
    #[error("Push delivery persistence unavailable")]
    Storage,
    /// A child task failed.
    #[error("Push delivery task failed")]
    Task,
}

/// The worker's dependencies.
#[derive(Clone)]
pub struct Worker {
    db: Db,
    js: jetstream::Context,
    settings: NotifySettings,
    core: core_client::Client,
    /// `None` when no TLS configuration can be made: every attempt fails `APNS_TEMPORARY`.
    apns: Option<apns::Client>,
    /// `None` when no TLS configuration can be made: every Android attempt fails temporarily.
    fcm: Option<fcm::Client>,
    web: web_push::Channel,
}

/// The devices of one attempt.
struct Targets {
    native: Vec<store::Target>,
    web: Vec<store::WebTarget>,
}

/// The devices of one attempt that are gone.
#[derive(Default)]
struct Gone {
    native: Vec<(uuid::Uuid, Secret<String>)>,
    web: Vec<store::WebTarget>,
}

/// What the devices of one attempt did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Tally {
    /// Accepted by APNs.
    pub delivered: i32,
    /// Retried later.
    pub temporary: u32,
    /// The longest Retry-After delay of FCM or a browser's push service observed on a retryable response.
    retry_after: Duration,
    /// Refused for good.
    pub rejected: u32,
    /// The vault refused the key (permanent).
    pub credential_refused: u32,
    /// The vault did not answer.
    pub credential_unavailable: u32,
    /// Browsers whose push service failed for now.
    pub web_temporary: u32,
    /// Browsers whose push service refused for good.
    pub web_rejected: u32,
    /// Browsers the title and body do not fit (kn-dev spec p6/14 R15).
    pub web_payload: u32,
}

impl Tally {
    /// The attempt's result: `Ok(delivered)` or the failure to record.
    pub fn result(&self) -> Result<i32, store::Failure> {
        if self.delivered > 0 {
            return Ok(self.delivered);
        }
        if self.credential_unavailable > 0 {
            return Err(store::Failure::CredentialUnavailable);
        }
        if self.temporary > 0 {
            return Err(store::Failure::Temporary);
        }
        if self.web_temporary > 0 {
            return Err(store::Failure::WebTemporary);
        }
        if self.credential_refused > 0 {
            return Err(store::Failure::CredentialRefused);
        }
        if self.rejected > 0 {
            return Err(store::Failure::Rejected);
        }
        if self.web_payload > 0 {
            return Err(store::Failure::WebPayload);
        }
        if self.web_rejected > 0 {
            return Err(store::Failure::WebRejected);
        }
        Ok(0)
    }
}

impl Worker {
    /// The worker; `roots` is the APNs TLS trust, `web` the browsers' push services.
    pub fn new(
        db: Db,
        js: jetstream::Context,
        settings: NotifySettings,
        core: core_client::Client,
        roots: &kn_egress::Roots,
        web: web_push::Channel,
    ) -> Self {
        Self {
            db,
            js,
            settings,
            core,
            apns: apns::Client::new(roots),
            fcm: fcm::Client::new(roots),
            web,
        }
    }

    /// The same worker sending through `client` (tests: a stand-in's trust).
    pub fn with_client(mut self, client: apns::Client) -> Self {
        self.apns = Some(client);
        self
    }

    /// The same worker sending Android pushes through `client` (tests: a stand-in's trust).
    pub fn with_fcm_client(mut self, client: fcm::Client) -> Self {
        self.fcm = Some(client);
        self
    }

    /// The background task.
    pub fn task(&self) -> kn_service::BackgroundTask {
        let worker = self.clone();
        kn_service::BackgroundTask::critical("notify push delivery", move |cancel| {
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
                match queue::push_consumer(&self.js, lease).await {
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
            queue::decode_push(message.subject.as_str(), header, node, &message.payload)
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
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-notify:push/worker"))
            .await
            .map_err(|_| Error::Storage)?;
        let claim = store::claim(
            &mut tx,
            queued.push_id,
            values.lease(),
            values.max_attempts(),
        )
        .await
        .map_err(|_| Error::Storage)?;
        let attempt = match claim {
            store::Claim::Send(attempt) => {
                let targets = Targets {
                    native: store::targets(&mut tx, attempt.recipient)
                        .await
                        .map_err(|_| Error::Storage)?,
                    web: store::web_targets(&mut tx, attempt.recipient)
                        .await
                        .map_err(|_| Error::Storage)?,
                };
                tx.commit().await.map_err(|_| Error::Storage)?;
                (attempt, targets)
            }
            other => {
                tx.commit().await.map_err(|_| Error::Storage)?;
                return match other {
                    store::Claim::Defer(delay) => nak(&message, delay).await,
                    _ => message.double_ack().await.map_err(|_| Error::Broker),
                };
            }
        };
        let (attempt, targets) = attempt;
        let mut tally = Tally::default();
        let mut gone = Gone::default();
        self.browsers(
            tenant.as_uuid(),
            &attempt,
            &targets.web,
            &values,
            (&mut tally, &mut gone.web),
        )
        .await;
        self.native(
            tenant.as_uuid(),
            &attempt,
            &targets.native,
            &values,
            (&mut tally, &mut gone.native),
        )
        .await;
        let mut tx = self
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-notify:push/worker"))
            .await
            .map_err(|_| Error::Storage)?;
        for (id, token) in &gone.native {
            store::prune(&mut tx, *id, token)
                .await
                .map_err(|_| Error::Storage)?;
        }
        for target in &gone.web {
            store::prune_web(&mut tx, attempt.recipient, target)
                .await
                .map_err(|_| Error::Storage)?;
        }
        let settled = match tally.result() {
            Ok(delivered) => store::sent(&mut tx, attempt.id, attempt.fence, delivered)
                .await
                .map_err(|_| Error::Storage)?
                .then_some(None),
            Err(failure) => store::failed(
                &mut tx,
                attempt.id,
                attempt.fence,
                failure,
                values.max_attempts(),
                values.backoff(),
                tally.retry_after,
            )
            .await
            .map_err(|_| Error::Storage)?
            .map(Some),
        };
        tx.commit().await.map_err(|_| Error::Storage)?;
        match settled {
            Some(Some(store::After::Retry(delay))) => nak(&message, delay).await,
            Some(_) => message.double_ack().await.map_err(|_| Error::Broker),
            None => nak(&message, Duration::from_secs(1)).await,
        }
    }

    /// Sends to every browser (kn-dev spec p6/14 R11). Core opens each one by the enrollment read
    /// with the claim; the subscription and the key live for this send only.
    async fn browsers(
        &self,
        tenant: uuid::Uuid,
        attempt: &store::Attempt,
        targets: &[store::WebTarget],
        values: &crate::settings::Values,
        (tally, gone): (&mut Tally, &mut Vec<store::WebTarget>),
    ) {
        if targets.is_empty() {
            return;
        }
        let Ok(payload) = web_payload(attempt) else {
            tally.web_payload += 1;
            return;
        };
        let denied = self.settings.platform().web_push_denied_cidrs();
        let Some((egress, policy)) = self.web.guard(denied) else {
            tally.web_temporary += 1;
            return;
        };
        for target in targets {
            let opened = self
                .core
                .web_push_delivery(
                    &core_client::WebDevice {
                        tenant,
                        member: attempt.recipient,
                        device: target.id,
                        revision: target.web_revision,
                        app_id: &target.app_id,
                    },
                    self.web.origins(),
                    values.core_timeout(),
                )
                .await;
            let opened = match opened {
                Ok(opened) => opened,
                Err(core_client::VaultError::Unavailable) => {
                    tally.credential_unavailable += 1;
                    continue;
                }
                Err(core_client::VaultError::Refused(_)) => {
                    tally.credential_refused += 1;
                    continue;
                }
            };
            let sent = web_push::send(
                egress,
                &policy,
                web_push::Delivery {
                    subscription: &opened.subscription,
                    key: &opened.key,
                    private_key: &opened.private_key,
                    payload: &payload,
                    ttl: values.web_push_ttl(),
                },
                std::time::SystemTime::now(),
            )
            .await;
            match sent {
                Ok(web_push::Outcome::Accepted) => tally.delivered += 1,
                Ok(web_push::Outcome::Gone) => gone.push(target.clone()),
                Ok(web_push::Outcome::Retry(delay)) => {
                    tally.web_temporary += 1;
                    tally.retry_after = tally.retry_after.max(delay);
                }
                Ok(web_push::Outcome::Rejected) => tally.web_rejected += 1,
                // A listed service whose name resolved to a refused address: never sent to, and
                // tried again, since the service itself is on the list.
                Err(web_push::Error::Destination | web_push::Error::Unavailable) => {
                    tally.web_temporary += 1;
                }
                Err(web_push::Error::Payload) => tally.web_payload += 1,
                Err(web_push::Error::Crypto) => tally.credential_refused += 1,
            }
        }
    }

    /// Sends to every native device: the tally, and the devices to delete.
    async fn native(
        &self,
        tenant: uuid::Uuid,
        attempt: &store::Attempt,
        targets: &[store::Target],
        values: &crate::settings::Values,
        (tally, gone): (&mut Tally, &mut Vec<(uuid::Uuid, Secret<String>)>),
    ) {
        if targets.is_empty() {
            return;
        }
        let workspace = match self.core.tenant(tenant, values.core_timeout()).await {
            Ok(Some(found)) => values.tenant_app_url(&found.slug),
            _ => {
                tally.temporary += 1;
                return;
            }
        };
        if workspace.is_empty() {
            tally.rejected += 1;
            return;
        }
        let body = payload::build(&payload::Parts {
            title: attempt.title.expose(),
            body: attempt.body.expose(),
            template_key: &attempt.template_key,
            workspace: &workspace,
            notification_id: attempt.inbox_id.unwrap_or(attempt.id),
            route: &attempt.route,
            params: &attempt.params,
        })
        .to_string();
        let allowed = values.apple_app_ids();
        // R35, R42: a tap marks the inbox row read when there is one.
        let shown_id = attempt.inbox_id.unwrap_or(attempt.id);
        let collapse = shown_id.to_string();
        let mut keys: HashMap<String, Result<apns::Key, core_client::VaultError>> = HashMap::new();
        let mut accounts: HashMap<String, Result<fcm::Account, core_client::VaultError>> =
            HashMap::new();
        for target in targets {
            if target.platform == "android" {
                self.android(
                    attempt,
                    target,
                    &workspace,
                    values,
                    &mut accounts,
                    (&mut *tally, &mut *gone),
                )
                .await;
                continue;
            }
            let Some(client) = self.apns.as_ref() else {
                tally.temporary += 1;
                continue;
            };
            let Some(environment) = apns::Environment::parse(&target.environment) else {
                tally.rejected += 1;
                continue;
            };
            let Some(base) = values.apns_base(environment) else {
                tally.rejected += 1;
                continue;
            };
            if !allowed.iter().any(|id| id == &target.app_id) {
                // The platform dropped the app: no key may be read for it.
                tally.credential_refused += 1;
                continue;
            }
            let notification = apns::Notification {
                base: &base,
                app_id: &target.app_id,
                device_token: &target.token,
                payload: body.as_bytes(),
                collapse_id: &collapse,
                timeout: values.apns_timeout(),
            };
            let mut outcome = None;
            for _ in 0..2 {
                let token = match client.cached_token(&target.app_id) {
                    Some(token) => token,
                    None => {
                        if !keys.contains_key(&target.app_id) {
                            let read = self
                                .core
                                .apns_key(&target.app_id, values.core_timeout())
                                .await;
                            keys.insert(target.app_id.clone(), read);
                        }
                        match keys.get(&target.app_id) {
                            None => {
                                outcome = Some(Err(store::Failure::CredentialUnavailable));
                                break;
                            }
                            Some(key) => match key {
                                Ok(key) => match client.sign_token(&target.app_id, key) {
                                    Some(token) => token,
                                    None => {
                                        outcome = Some(Err(store::Failure::CredentialRefused));
                                        break;
                                    }
                                },
                                Err(core_client::VaultError::Unavailable) => {
                                    outcome = Some(Err(store::Failure::CredentialUnavailable));
                                    break;
                                }
                                Err(core_client::VaultError::Refused(_)) => {
                                    outcome = Some(Err(store::Failure::CredentialRefused));
                                    break;
                                }
                            },
                        }
                    }
                };
                match client.send(&notification, &token).await {
                    apns::Outcome::TokenRefused => {
                        client.drop_token(&target.app_id);
                        outcome = Some(Ok(apns::Outcome::TokenRefused));
                    }
                    other => {
                        outcome = Some(Ok(other));
                        break;
                    }
                }
            }
            match outcome {
                Some(Ok(apns::Outcome::Delivered)) => tally.delivered += 1,
                Some(Ok(apns::Outcome::Unregistered)) => {
                    gone.push((target.id, Secret::new(target.token.expose().clone())));
                }
                Some(Ok(apns::Outcome::Temporary)) => tally.temporary += 1,
                Some(Ok(apns::Outcome::Rejected | apns::Outcome::TokenRefused)) | None => {
                    tally.rejected += 1;
                }
                Some(Err(store::Failure::CredentialUnavailable)) => {
                    tally.credential_unavailable += 1
                }
                Some(Err(_)) => tally.credential_refused += 1,
            }
        }
    }
}

impl Worker {
    /// One Android device through FCM (kn-dev spec p10/13 R41): the access token comes from the
    /// in-memory cache or a fresh grant; a `401` or `403` drops it once and retries.
    async fn android(
        &self,
        attempt: &store::Attempt,
        target: &store::Target,
        workspace: &str,
        values: &crate::settings::Values,
        accounts: &mut HashMap<String, Result<fcm::Account, core_client::VaultError>>,
        (tally, gone): (&mut Tally, &mut Vec<(uuid::Uuid, Secret<String>)>),
    ) {
        let Some(client) = self.fcm.as_ref() else {
            tally.temporary += 1;
            return;
        };
        if !values
            .android_app_ids()
            .iter()
            .any(|id| id == &target.app_id)
        {
            tally.credential_refused += 1;
            return;
        }
        if !accounts.contains_key(&target.app_id) {
            let read = self
                .core
                .fcm_account(&target.app_id, values.core_timeout())
                .await;
            accounts.insert(target.app_id.clone(), read);
        }
        let account = match accounts.get(&target.app_id) {
            Some(Ok(account)) => account,
            Some(Err(core_client::VaultError::Unavailable)) | None => {
                tally.credential_unavailable += 1;
                return;
            }
            Some(Err(core_client::VaultError::Refused(_))) => {
                tally.credential_refused += 1;
                return;
            }
        };
        let (base, token_url, timeout) = values.fcm();
        let request = fcm::message(
            &fcm::Parts {
                title: attempt.title.expose(),
                body: attempt.body.expose(),
                template_key: &attempt.template_key,
                workspace,
                notification_id: attempt.inbox_id.unwrap_or(attempt.id),
                route: &attempt.route,
                params: &attempt.params,
                collapse_key: attempt.collapse_key.as_deref(),
            },
            target.token.expose(),
            false,
        );
        let mut result = fcm::Outcome::Temporary;
        for _ in 0..2 {
            let access = match client.cached(&target.app_id) {
                Some(access) => access,
                None => match client
                    .exchange(&target.app_id, account, &token_url, timeout)
                    .await
                {
                    Ok(access) => access,
                    Err(outcome) => {
                        result = outcome;
                        break;
                    }
                },
            };
            let (outcome, retry_after) = client
                .send(&base, &account.project_id, &access, &request, timeout)
                .await;
            result = outcome;
            if outcome == fcm::Outcome::Temporary
                && let Some(delay) = retry_after
            {
                tally.retry_after = tally.retry_after.max(delay);
            }
            if outcome == fcm::Outcome::TokenRefused {
                client.drop_token(&target.app_id);
                continue;
            }
            break;
        }
        match result {
            fcm::Outcome::Delivered => tally.delivered += 1,
            fcm::Outcome::Unregistered => {
                gone.push((target.id, Secret::new(target.token.expose().clone())));
            }
            fcm::Outcome::Temporary => tally.temporary += 1,
            fcm::Outcome::Rejected | fcm::Outcome::TokenRefused => tally.rejected += 1,
        }
    }
}

/// The document every browser of the attempt gets: the message's id, its text and its path (R14).
fn web_payload(attempt: &store::Attempt) -> Result<web_push::Payload<'_>, web_push::Error> {
    web_push::Payload::new(
        attempt.id,
        attempt.title.expose(),
        attempt.body.expose(),
        &attempt.web_path,
    )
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

    #[test]
    fn a_tally_settles_the_attempt() {
        let tally = |delivered, temporary, rejected| Tally {
            delivered,
            temporary,
            rejected,
            ..Tally::default()
        };
        assert_eq!(
            Tally::default().result(),
            Ok(0),
            "no device: sent, delivered 0"
        );
        assert_eq!(tally(1, 1, 1).result(), Ok(1));
        assert_eq!(tally(0, 1, 1).result(), Err(store::Failure::Temporary));
        assert_eq!(tally(0, 0, 1).result(), Err(store::Failure::Rejected));
        let refused = Tally {
            credential_refused: 1,
            ..Tally::default()
        };
        assert_eq!(refused.result(), Err(store::Failure::CredentialRefused));
        // A browser that fails for good fails nothing for the others.
        let mixed = Tally {
            delivered: 1,
            web_rejected: 1,
            web_payload: 1,
            ..Tally::default()
        };
        assert_eq!(mixed.result(), Ok(1));
        let browser = Tally {
            web_temporary: 1,
            web_rejected: 1,
            ..Tally::default()
        };
        assert_eq!(browser.result(), Err(store::Failure::WebTemporary));
    }

    fn attempt(body: String) -> store::Attempt {
        store::Attempt {
            id: uuid::Uuid::from_u128(42),
            fence: 1,
            recipient: uuid::Uuid::from_u128(1),
            template_key: "alert.opened".into(),
            title: Secret::new("Available".into()),
            body: Secret::new(body),
            route: "core.app.inbox".into(),
            params: serde_json::json!({}),
            web_path: "/items/42".into(),
            inbox_id: None,
            collapse_key: None,
        }
    }

    /// Kn-dev spec p6/14 R15: what does not fit, once escaped, fails for good and is not retried.
    #[test]
    fn an_oversized_browser_message_fails_once() {
        assert!(web_payload(&attempt("A slot has opened".into())).is_ok());
        // 2000 quotes fit unescaped and are 4000 bytes in the document.
        for body in ["x".repeat(4000), "\"".repeat(2000)] {
            assert_eq!(
                web_payload(&attempt(body)).err(),
                Some(web_push::Error::Payload)
            );
        }
        let tally = Tally {
            web_payload: 1,
            ..Tally::default()
        };
        let failure = tally.result().unwrap_err();
        assert_eq!(failure, store::Failure::WebPayload);
        assert!(!failure.retryable());
        assert_eq!(failure.code(), "WEB_PUSH_PAYLOAD");
    }
}
