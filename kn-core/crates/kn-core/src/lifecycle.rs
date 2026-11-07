//! The core's health checks and shutdown steps.

use std::time::Duration;

use kn_db::Db;
use kn_nats::Nats;
use kn_service::{HealthCheck, HealthStatus, ShutdownPhase, ShutdownStep};

/// How long the NATS connection may take to flush and close at shutdown (spec p1/05 R20).
pub(crate) const NATS_DRAIN_TIMEOUT: Duration = Duration::from_secs(10);

/// `/actuator/health` reports a NATS outage; readiness never does (spec p1/01 R3, R4; p1/05
/// C3): writes keep working and their events wait in the outbox.
pub(crate) fn nats_health(nats: Nats) -> HealthCheck {
    HealthCheck::new("nats", move || {
        let connected = nats.is_connected();
        async move {
            if connected {
                HealthStatus::Up
            } else {
                HealthStatus::OutOfService
            }
        }
    })
}

/// After the background tasks (the relay, the consumers) have stopped: drain NATS
/// (`Messaging`), then close the pool (`Storage`) (spec p1/05 R20).
pub(crate) fn shutdown_steps(db: Db, nats: Nats) -> [ShutdownStep; 2] {
    [
        ShutdownStep::new("nats", ShutdownPhase::Messaging, move || async move {
            if let Err(error) = nats.drain(NATS_DRAIN_TIMEOUT).await {
                tracing::warn!(%error, "NATS drain failed");
            }
        }),
        ShutdownStep::new("database pool", ShutdownPhase::Storage, move || async move {
            db.close().await;
        }),
    ]
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use kn_service::Exit;
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
    use tracing::field::{Field, Visit};
    use tracing_subscriber::Layer;
    use tracing_subscriber::layer::{Context, SubscriberExt as _};

    use crate::testing::{Running, migrated, private_nats};

    /// Records the `step` field of every event: the shutdown steps, in the order they ran.
    #[derive(Clone, Default)]
    struct Steps(Arc<Mutex<Vec<String>>>);

    impl<S: tracing::Subscriber> Layer<S> for Steps {
        fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
            struct StepField(Option<String>);
            impl Visit for StepField {
                fn record_str(&mut self, field: &Field, value: &str) {
                    if field.name() == "step" {
                        self.0 = Some(value.to_owned());
                    }
                }
                fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
                    if field.name() == "step" {
                        self.0 = Some(format!("{value:?}").trim_matches('"').to_owned());
                    }
                }
            }
            let mut step = StepField(None);
            event.record(&mut step);
            if let Some(step) = step.0 {
                self.0.lock().unwrap().push(step);
            }
        }
    }

    /// R20: shutdown drains NATS before it closes the database pool, and the connection is
    /// closed afterwards.
    #[sqlx::test(migrations = false)]
    async fn shutdown_drains_nats_before_db(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let (server, nats) = private_nats().await;
        let steps = Steps::default();
        // `sqlx::test` runs on a current-thread runtime, so the process's tasks run on this
        // thread and see this subscriber.
        let _guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(steps.clone()));
        let running = Running::start(tdb.db(), nats.clone()).await;
        running.wait_ready().await;
        assert_eq!(running.stop().await, Exit::Clean);
        assert_eq!(*steps.0.lock().unwrap(), ["nats", "database pool"]);
        // The drained connection closes: the server stops listing it.
        let closed = tokio::time::timeout(Duration::from_secs(5), async {
            while !server
                .private()
                .monitor_get("/connz")
                .unwrap()
                .contains("\"num_connections\": 0")
            {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await;
        assert!(closed.is_ok(), "{}", server.private().monitor_get("/connz").unwrap());
    }
}
