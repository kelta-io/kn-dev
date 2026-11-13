//! Real supervised config follower + HTTP layers + JetStream; no manual Settings::load.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use axum::{Json, Router, extract::State, http::StatusCode, response::IntoResponse, routing::get};
use kn_config::Secret;
use kn_nats::{
    EventContext, NatsOptions, PlatformEvent,
    config::{ConfigChange, ConfigChanged},
    event_types,
    testing::NatsServer,
};
use kn_outbox::{OutgoingMessage, Publisher as _};
use kn_service::{BuildInfo, Process, Routes, Service, Signals, StartupTask};
use kn_settings::{HttpLayers, Layers, PlatformValue, Scope, Settings};
use std::{collections::BTreeMap, sync::RwLock, time::Duration};
use tokio::{net::TcpListener, sync::mpsc};
use uuid::Uuid;

struct Source {
    available: AtomicBool,
    layers: RwLock<Layers>,
    calls: mpsc::UnboundedSender<()>,
}
async fn read_layers(State(source): State<Arc<Source>>) -> axum::response::Response {
    let _ = source.calls.send(());
    if !source.available.load(Ordering::Acquire) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    Json(source.layers.read().unwrap().clone()).into_response()
}
async fn eventually(mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut ticks = tokio::time::interval(Duration::from_millis(5));
        while !condition() {
            ticks.tick().await;
        }
    })
    .await
    .expect("supervised configuration transition");
}

#[tokio::test]
async fn real_config_task_loads_before_ready_recovers_failure_and_applies_next_change() {
    let server = NatsServer::start();
    let nats = Nats::connect(
        &server.config(),
        "notify-config-lifecycle",
        NatsOptions::default(),
    )
    .unwrap();
    nats.wait_connected(Duration::from_secs(10)).await.unwrap();
    kn_nats::streams::provision(
        &nats,
        &kn_nats::streams::CORE_STREAMS,
        kn_nats::StreamDecl::defaults,
    )
    .await
    .unwrap();
    let (calls, mut called) = mpsc::unbounded_channel();
    let source = Arc::new(Source {
        available: AtomicBool::new(false),
        layers: RwLock::new(Layers {
            definitions: crate::settings::definitions(),
            values: [
                ("notify.smtp.host", serde_json::json!("relay.example.test")),
                ("notify.smtp.port", serde_json::json!(2525)),
                ("notify.smtp.tls", serde_json::json!("none")),
                (
                    "notify.from.address",
                    serde_json::json!("sender@example.test"),
                ),
            ]
            .into_iter()
            .map(|(key, value)| PlatformValue {
                scope: Scope::Platform,
                tier_id: None,
                key: key.into(),
                value,
            })
            .collect(),
            ..Layers::default()
        }),
        calls,
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap())
        .parse()
        .unwrap();
    let router = Router::new()
        .route("/internal/settings/layers", get(read_layers))
        .with_state(source.clone());
    let http_task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let layers = Arc::new(
        HttpLayers::new(
            &url,
            Secret::new("config-test-token".into()),
            crate::settings::PREFIXES
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
            Duration::from_secs(1),
        )
        .unwrap(),
    );
    let settings = NotifySettings::new(Settings::new(layers, crate::settings::fallback_registry()));
    let synchronized = Arc::new(AtomicBool::new(false));
    let check_settings = settings.clone();
    let check_sync = synchronized.clone();
    let service = Service::new("notify-config-regression", Routes::new())
        .before_ready_task(config_task(
            nats.clone(),
            settings.clone(),
            synchronized.clone(),
            crate::module_calls::Calls::new(
                crate::core_client::Client::new(
                    url.clone(),
                    Secret::new("config-test-token".into()),
                )
                .unwrap(),
                settings.clone(),
            ),
        ))
        .startup_task(StartupTask::new(
            "actual initial settings admission",
            move || {
                let ready = initial_settings_ready(&check_settings, &check_sync);
                async move {
                    if ready {
                        Ok(())
                    } else {
                        Err(BoxError::from("settings pending"))
                    }
                }
            },
        ));
    let process = Process::new(BuildInfo {
        name: "notify-config-test",
        version: "0.0.0",
    })
    .timings(Timings {
        backoff_initial: Duration::from_millis(10),
        backoff_max: Duration::from_millis(20),
        drain_delay: Duration::ZERO,
        shutdown_deadline: Duration::from_secs(5),
        ..Timings::default()
    })
    .service(service);
    let readiness = process.readiness();
    let (signals, signal_rx) = Signals::channel();
    let task = tokio::spawn(process.run(Vec::new(), signal_rx));
    tokio::time::timeout(Duration::from_secs(10), called.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        !readiness.is_ready(),
        "failed HTTP load must not admit readiness"
    );
    assert!(!initial_settings_ready(&settings, &synchronized));
    assert!(!settings.settings().is_loaded());
    source.available.store(true, Ordering::Release);
    eventually(|| readiness.is_ready()).await;
    assert!(settings.settings().is_loaded());
    assert!(synchronized.load(Ordering::Acquire));
    let relay = settings.platform().relay();
    let effective = relay.settings();
    assert_eq!(effective.host, Some("relay.example.test"));
    assert_eq!(effective.from_address, Some("sender@example.test"));
    assert_eq!(effective.port, 2525);
    assert_eq!(effective.tls, crate::smtp::Tls::None);
    assert!(effective.timeout > Duration::ZERO);
    assert!(effective.max_bytes > 0);
    source
        .layers
        .write()
        .unwrap()
        .values
        .iter_mut()
        .find(|v| v.key == "notify.smtp.host")
        .unwrap()
        .value = serde_json::json!("next.example.test");
    let event = PlatformEvent::new(
        event_types::CONFIG_CHANGED,
        None,
        &EventContext::default(),
        ConfigChanged {
            collection: kn_settings::SETTING_PLATFORM_VALUES.into(),
            record_id: Uuid::now_v7(),
            change: ConfigChange::Updated,
            version: Some(1),
            changed_fields: vec!["value".into()],
            parents: BTreeMap::new(),
        },
    );
    let ack = nats
        .send(OutgoingMessage {
            subject: kn_nats::config::subject(kn_settings::SETTING_PLATFORM_VALUES, None),
            headers: vec![
                ("Nats-Msg-Id".into(), event.event_id.to_string()),
                ("Kelta-Outbox-Seq".into(), "1".into()),
            ],
            payload: event.to_bytes().unwrap().into(),
            id: event.event_id,
        })
        .await
        .unwrap();
    ack.await.unwrap();
    eventually(|| settings.platform().relay().settings().host == Some("next.example.test")).await;
    assert!(readiness.is_ready());
    signals.send();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), task)
            .await
            .unwrap()
            .unwrap()
            .code(),
        0
    );
    http_task.abort();
}
