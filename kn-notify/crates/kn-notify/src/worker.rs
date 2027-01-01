//! Supervised delivery: stop fetching on cancellation, drain in-flight work until the process
//! deadline, and leave uncommitted leases recoverable when the supervisor aborts at that deadline.
use crate::{
    attachments, core_client, delivery::AfterFailure, metrics, queue, settings::NotifySettings,
    smtp, store, tls::Roots, unsubscribe::token,
};
use async_nats::jetstream::{self, AckKind, Message};
use futures::StreamExt as _;
use kn_db::Db;
use std::time::{Duration, Instant};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
/// The span of one delivery attempt.
pub const DELIVERY_SPAN: &str = "kn.notify.delivery";
/// Static task failures; the shared supervisor never receives SMTP/database payload diagnostics.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Broker fetch/ack failed; no uncommitted work is acknowledged.
    #[error("Notification delivery broker unavailable")]
    Broker,
    /// Tenant settings could not be loaded.
    #[error("Notification delivery settings unavailable")]
    Settings,
    /// Database transaction could not safely commit the claim/outcome.
    #[error("Notification delivery persistence unavailable")]
    Storage,
    /// A supervised child panicked or exited unexpectedly.
    #[error("Notification delivery task failed")]
    Task,
}
/// Cloneable worker dependencies. No secret/config/content Debug output.
#[derive(Clone)]
pub struct Worker {
    db: Db,
    js: jetstream::Context,
    settings: NotifySettings,
    core: core_client::Client,
    roots: Roots,
    /// A tenant relay's connector (kn-dev spec p5/12 C6); `None` only when the roots make no
    /// TLS configuration, which fails every tenant attempt `TLS_FAILED`.
    egress: Option<std::sync::Arc<kn_egress::Egress>>,
    /// The unsubscribe token's key ring (kn-dev spec p5/13 C6, C7).
    keys: std::sync::Arc<core_protection::FieldKeys>,
}
impl Worker {
    /// Constructs the worker; stream provisioning and schema checks are separate startup tasks.
    /// `core` reads the relay credential per attempt; `roots` is the relay's TLS trust.
    pub fn new(
        db: Db,
        js: jetstream::Context,
        settings: NotifySettings,
        core: core_client::Client,
        roots: Roots,
        keys: std::sync::Arc<core_protection::FieldKeys>,
    ) -> Self {
        let egress = kn_egress::Egress::new(&roots).ok().map(std::sync::Arc::new);
        Self {
            db,
            js,
            settings,
            core,
            roots,
            egress,
            keys,
        }
    }
    /// The `List-Unsubscribe` URL of a bulk attempt (kn-dev spec p5/13 C6), or of one that is part of
    /// a report schedule (kn-dev spec p11/06 R19): the token minted now (C7) and never stored, the
    /// slug read fresh from core.
    async fn unsubscribe_link(
        &self,
        tenant: uuid::Uuid,
        attempt: &store::Attempt,
        values: &crate::settings::Values,
    ) -> Result<String, crate::delivery::Failure> {
        use crate::delivery::Failure;
        let base = values.public_base_url();
        if base.is_none() {
            return Err(Failure::UnsubscribeNotConfigured);
        }
        let slug = self
            .core
            .tenant(tenant, values.core_timeout())
            .await
            .ok()
            .flatten()
            .map(|found| found.slug)
            .ok_or(Failure::TenantUnavailable)?;
        let address = attempt.recipient.expose();
        let token = match attempt.stop {
            Some(schedule) => token::seal_stop(&self.keys, tenant, schedule, attempt.user, address),
            None => token::seal(&self.keys, tenant, attempt.id, address),
        }
        .ok_or(Failure::Protocol)?;
        crate::delivery::unsubscribe_link(base.as_deref(), &slug, &token)
    }
    /// The From name of an attempt at the message's node (kn-dev spec p9/08 R20, C12): `None`
    /// keeps the relay's, read from kn-notify's own settings view (the root's, as before). A
    /// message at another node reads `notify.from.name` there from core's effective route, fresh
    /// for each attempt and within `notify.core-call.timeout-ms`; a `null` there is "as today",
    /// the root's name. A failed read fails the attempt, retried like a relay timeout, so a
    /// message never goes out under another node's name. A per-message `fromName` (port v2)
    /// wins, so no read is made for one.
    async fn node_from_name(
        &self,
        tenant: uuid::Uuid,
        attempt: &store::Attempt,
        values: &crate::settings::Values,
    ) -> Result<Option<String>, crate::delivery::Failure> {
        let Some(node) = attempt.org_node else {
            return Ok(None);
        };
        if attempt.headers.from_name.is_some() {
            return Ok(None);
        }
        self.core
            .from_name_at(tenant, node, values.core_timeout())
            .await
            .map_err(|_| crate::delivery::Failure::SettingsUnavailable)
    }
    /// The From address of an attempt through the tenant's own relay at the message's node
    /// (kn-dev spec p9/10 R34, C13): `notify.relay.from-address` read fresh at a non-root
    /// message's node from core's effective route, within `notify.core-call.timeout-ms`, so a
    /// node's address (else its nearest ancestor's, else the tenant's) is the sender. `Ok(None)`
    /// keeps the relay's own (a root message, the platform relay, or a port call's own
    /// `fromAddress`). A `null` there is no address, `RELAY_NOT_CONFIGURED` as at the root. A
    /// failed read fails the attempt `TENANT_UNAVAILABLE`, retried with backoff, as the name's.
    /// The platform relay always sends from `notify.from.address` (p5/12 C10): no read.
    async fn node_from_address(
        &self,
        tenant: uuid::Uuid,
        attempt: &store::Attempt,
        relay: &crate::settings::Relay,
        values: &crate::settings::Values,
    ) -> Result<Option<NodeAddress>, crate::delivery::Failure> {
        let Some(node) = attempt.org_node else {
            return Ok(None);
        };
        if relay.tenant().is_none() || attempt.headers.from_address.is_some() {
            return Ok(None);
        }
        self.core
            .relay_from_address_at(tenant, node, values.core_timeout())
            .await
            .map(|address| Some(NodeAddress(address)))
            .map_err(|_| crate::delivery::Failure::SettingsUnavailable)
    }
    /// The background task name is part of the service wiring inventory.
    pub fn task(&self) -> kn_service::BackgroundTask {
        let worker = self.clone();
        kn_service::BackgroundTask::critical("notify email delivery", move |cancel| {
            let worker = worker.clone();
            async move {
                worker
                    .run(cancel)
                    .await
                    .map_err(|error| Box::new(error) as kn_service::BoxError)
            }
        })
    }
    /// Runs at most the live configured number of deliveries. Pull batches contain one message
    /// and are requested only with a free process slot, avoiding hidden prefetched in-flight jobs.
    pub async fn run(&self, cancel: CancellationToken) -> Result<(), Error> {
        let mut lease = self.settings.platform().lease();
        // `None` after any broker failure: the consumer is made again once the broker answers.
        let mut consumer = None;
        let mut jobs = JoinSet::new();
        loop {
            if cancel.is_cancelled() {
                break;
            }
            while jobs.len() >= self.settings.platform().concurrency() {
                tokio::select! {_ = cancel.cancelled()=>break, done=jobs.join_next()=>{finish(done)?;}}
                if cancel.is_cancelled() {
                    break;
                }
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
                match queue::consumer(&self.js, lease).await {
                    Ok(made) => consumer = Some(made),
                    Err(_) => {
                        if !broker_down(&cancel).await {
                            break;
                        }
                    }
                }
                continue;
            };
            let fetched = tokio::select! {_ = cancel.cancelled()=>break, batch=ready.fetch().max_messages(1).expires(Duration::from_secs(1)).messages()=>batch};
            let Ok(mut batch) = fetched else {
                consumer = None;
                if !broker_down(&cancel).await {
                    break;
                }
                continue;
            };
            let message =
                tokio::select! {_ = cancel.cancelled()=>break, message=batch.next()=>message};
            let Some(message) = message else { continue };
            let Ok(message) = message else {
                consumer = None;
                if !broker_down(&cancel).await {
                    break;
                }
                continue;
            };
            let worker = self.clone();
            // One root span per delivery attempt, stamped once the message names its tenant
            // consistently (kn-dev spec p5/17 C5).
            let span = tracing::info_span!(parent: None, DELIVERY_SPAN);
            jobs.spawn(tracing::Instrument::instrument(
                async move { worker.deliver(message).await },
                span,
            ));
        }
        // No cancellation select here: the outer shared supervisor owns the common deadline.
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
            queue::decode(message.subject.as_str(), header, node, &message.payload)
        else {
            metrics::discarded();
            return message.double_ack().await.map_err(|_| Error::Broker);
        };
        kn_telemetry::tenant::record(&tracing::Span::current(), tenant.as_uuid());
        let values = self
            .settings
            .tenant(tenant)
            .await
            .map_err(|_| Error::Settings)?;
        let scope = store::scope(tenant);
        let mut tx = self
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-notify:worker"))
            .await
            .map_err(|_| Error::Storage)?;
        let claim = store::claim(
            &mut tx,
            queued.message_id,
            values.lease(),
            values.max_attempts(),
        )
        .await
        .map_err(|_| Error::Storage)?;
        tx.commit().await.map_err(|_| Error::Storage)?;
        let mut attempt = match claim {
            store::Claim::Ack => return message.double_ack().await.map_err(|_| Error::Broker),
            store::Claim::Exhausted { source } => {
                metrics::failure(
                    crate::delivery::Failure::AttemptsExhausted,
                    values.relay().kind(),
                );
                metrics::transition(&source, "FAILED");
                return message.double_ack().await.map_err(|_| Error::Broker);
            }
            store::Claim::Defer(delay) => return nak(&message, delay).await,
            store::Claim::Send(attempt) => attempt,
        };
        metrics::transition(&attempt.source, "SENDING");
        let relay = values.relay();
        let mut settings = relay.settings();
        let started = Instant::now();
        // One link: a report's own stop, which leaves every other mail as it is, over the bulk one.
        let unsubscribe = if attempt.bulk || attempt.stop.is_some() {
            Some(
                self.unsubscribe_link(tenant.as_uuid(), &attempt, &values)
                    .await,
            )
        } else {
            None
        };
        // A caller's From (kn-dev spec p6/06 C13) goes only through the tenant relay in effect now
        // and in its domain: a tenant that dropped its relay since the send never borrows the
        // platform relay's reputation. Permanent, like any relay misconfiguration.
        let from_refused = attempt
            .headers
            .from_address
            .as_deref()
            .is_some_and(|from| !crate::ports::from_address(&relay, from));
        // No read for an attempt that already failed.
        let failed_already = from_refused || matches!(unsubscribe, Some(Err(_)));
        let node_name = if failed_already {
            Ok(None)
        } else {
            self.node_from_name(tenant.as_uuid(), &attempt, &values)
                .await
        };
        if let Ok(Some(name)) = &node_name {
            settings.from_name = Some(name.as_str());
        }
        let node_address = if failed_already || node_name.is_err() {
            Ok(None)
        } else {
            self.node_from_address(tenant.as_uuid(), &attempt, &relay, &values)
                .await
        };
        if let Ok(Some(NodeAddress(address))) = &node_address {
            settings.from_address = address.as_deref();
        }
        let node_failure = node_name.as_ref().err().or(node_address.as_ref().err());
        let link = match unsubscribe {
            Some(Ok(link)) => Ok(Some(link)),
            Some(Err(failure)) => Err(failure),
            None => Ok(None),
        };
        let ready = match (link, node_failure) {
            _ if from_refused => Err(crate::delivery::Failure::RelayNotConfigured),
            (Err(failure), _) | (Ok(_), Some(&failure)) => Err(failure),
            (Ok(link), None) => Ok(link),
        };
        if let (Ok(Some(link)), Some(schedule)) = (&ready, attempt.stop) {
            write_stop_link(&mut attempt.rendered, schedule, link);
        }
        let outcome = match ready {
            Ok(link) => {
                // The files, the credential read and the SMTP session share the lease renewal below.
                // The relay in effect is chosen per attempt (kn-dev spec p5/12 C3, D5).
                let future = async {
                    let files = attachments::read(
                        &self.core,
                        tenant.as_uuid(),
                        attempt.user,
                        &attempt.attachments,
                        values.attachment_bytes(),
                        values.attachment_timeout(),
                    )
                    .await?;
                    let prepared = smtp::prepare_with(
                        &settings,
                        &attempt.recipient,
                        &attempt.rendered,
                        attempt.id,
                        link.as_deref(),
                        &attempt.headers,
                        attempt.message_id.as_deref(),
                        &files,
                    )?;
                    drop(files);
                    smtp::deliver(
                        &relay,
                        tenant.as_uuid(),
                        self.egress.as_deref(),
                        &self.roots,
                        &self.core,
                        values.core_timeout(),
                        prepared,
                    )
                    .await
                };
                tokio::pin!(future);
                let heartbeat = (values.lease() / 3).max(Duration::from_millis(1));
                let mut renew = tokio::time::interval(heartbeat);
                renew.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                renew.tick().await;
                loop {
                    tokio::select! {outcome=&mut future=>break outcome,_=renew.tick()=>{
                        let mut tx=self.db.begin_tenant(&scope, kn_db::NodeBinding::root("kn-notify:worker")).await.map_err(|_|Error::Storage)?;
                        let owns=store::renew(&mut tx,attempt.id,attempt.fence,values.lease()).await.map_err(|_|Error::Storage)?;tx.commit().await.map_err(|_|Error::Storage)?;
                        if !owns{return nak(&message,Duration::from_secs(1)).await;}
                    }}
                }
            }
            Err(failure) => Err(failure),
        };
        metrics::duration(started.elapsed().as_secs_f64(), relay.kind());
        let mut tx = self
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-notify:worker"))
            .await
            .map_err(|_| Error::Storage)?;
        match outcome {
            Ok(message_id) => {
                let changed = store::sent(
                    &mut tx,
                    attempt.id,
                    attempt.fence,
                    &message_id,
                    relay.kind(),
                )
                .await
                .map_err(|_| Error::Storage)?;
                tx.commit().await.map_err(|_| Error::Storage)?;
                if changed {
                    metrics::transition(&attempt.source, "SENT");
                    message.double_ack().await.map_err(|_| Error::Broker)
                } else {
                    nak(&message, Duration::from_secs(1)).await
                }
            }
            Err(failure) => {
                let changed = store::failed(
                    &mut tx,
                    attempt.id,
                    attempt.fence,
                    failure,
                    values.max_attempts(),
                    values.backoff(),
                    relay.kind(),
                )
                .await
                .map_err(|_| Error::Storage)?;
                tx.commit().await.map_err(|_| Error::Storage)?;
                match changed {
                    Some(AfterFailure::Failed(reason)) => {
                        metrics::failure(reason, relay.kind());
                        metrics::transition(&attempt.source, "FAILED");
                        message.double_ack().await.map_err(|_| Error::Broker)
                    }
                    Some(AfterFailure::Retry(delay)) => {
                        metrics::failure(failure, relay.kind());
                        metrics::transition(&attempt.source, "QUEUED");
                        nak(&message, delay).await
                    }
                    None => nak(&message, Duration::from_secs(1)).await,
                }
            }
        }
    }
}
/// A broker outage (NATS down or restarting) is not a reason to stop the process that also serves
/// core's API: delivery waits for the broker and retries. Returns false when the worker is stopping.
async fn broker_down(cancel: &CancellationToken) -> bool {
    metrics::broker_unavailable("fetch");
    tokio::select! {
        _ = cancel.cancelled() => false,
        _ = tokio::time::sleep(BROKER_RETRY) => true,
    }
}
/// Delay between attempts to reach the broker again.
const BROKER_RETRY: Duration = Duration::from_secs(1);
/// An acknowledgement that the broker did not take leaves the message to be delivered again; the
/// claim fence makes a second delivery a no-op, so it is counted and not fatal.
fn finish(done: Option<Result<Result<(), Error>, tokio::task::JoinError>>) -> Result<(), Error> {
    match done {
        Some(Ok(Err(Error::Broker))) => {
            metrics::broker_unavailable("ack");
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
mod tests;

/// What stands for the stop link of `schedule` in a stored mail, until an attempt mints the link
/// (kn-dev spec p11/06 R19): a link is never stored.
pub fn stop_marker(schedule: uuid::Uuid) -> String {
    format!("kn-stop-{schedule}")
}

/// Puts `link` where the template wrote the variable [`crate::api::STOP_URL`].
fn write_stop_link(rendered: &mut crate::template::Rendered, schedule: uuid::Uuid, link: &str) {
    let marker = stop_marker(schedule);
    let put = |part: &kn_config::Secret<String>, link: &str| {
        kn_config::Secret::new(part.expose().replace(&marker, link))
    };
    rendered.html = put(&rendered.html, &crate::unsubscribe::escape(link));
    rendered.text = rendered.text.as_ref().map(|text| put(text, link));
}

/// A node's effective `notify.relay.from-address` (kn-dev spec p9/10 R34): `None` is `null`.
struct NodeAddress(Option<String>);
