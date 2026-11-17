//! Shared test fixtures: the platform stand-in for route calls, a stub HTTP backend, settings
//! over in-memory layers.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::settings::{ObservabilitySettings, definitions, fallback_registry};
use axum::extract::Request;
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures::future::BoxFuture;
use http::{HeaderMap, StatusCode};
use kn_module::installs::{KeyRefresh, KeyRefreshSender, TenantCheck, TenantCheckError};
use kn_module::testing::TestPlatform;
use kn_module::{Module, VersionFiles};
use kn_settings::{Layers, PlatformValue, Scope, Settings, testing::StaticLayers};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

pub(crate) use crate::package::version_files;

/// Every tenant is active.
pub(crate) struct Active;

impl TenantCheck for Active {
    fn active(&self, _tenant_id: Uuid) -> BoxFuture<'_, Result<bool, TenantCheckError>> {
        Box::pin(std::future::ready(Ok(true)))
    }
}

/// A platform stand-in signing native route calls for kn-observability.
pub(crate) struct Harness {
    pub(crate) platform: TestPlatform,
    dir: PathBuf,
    senders: Mutex<Vec<KeyRefreshSender>>,
}

impl Harness {
    pub(crate) async fn start() -> Self {
        let platform = TestPlatform::start_native(crate::config::MODULE_ID).await;
        platform.set_module(crate::config::MODULE_ID, crate::package::version());
        let dir = std::env::temp_dir().join(format!("kn-observability-{}", Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        Self {
            platform,
            dir,
            senders: Mutex::new(Vec::new()),
        }
    }

    /// A module builder over `files` with the harness's configuration.
    pub(crate) fn builder(&self, files: VersionFiles) -> kn_module::Builder {
        let config = self
            .platform
            .native_config(crate::config::MODULE_ID, &self.dir.join("internal-token"))
            .unwrap();
        let (sender, refresh) = KeyRefresh::channel();
        self.senders.lock().unwrap().push(sender);
        Module::builder(config, files)
            .tenant_check(Active)
            .key_refresh(refresh)
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// One request a stub received.
#[derive(Clone, Debug)]
pub(crate) struct Recorded {
    pub(crate) path: String,
    pub(crate) query: Vec<(String, String)>,
    pub(crate) headers: HeaderMap,
    pub(crate) body: Bytes,
}

impl Recorded {
    pub(crate) fn param(&self, name: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

type Responder = Arc<dyn Fn(&Recorded) -> Response + Send + Sync>;

/// A stub HTTP server on loopback.
pub(crate) struct Stub {
    pub(crate) url: String,
    pub(crate) requests: Arc<Mutex<Vec<Recorded>>>,
}

impl Stub {
    pub(crate) async fn start(
        responder: impl Fn(&Recorded) -> Response + Send + Sync + 'static,
    ) -> Self {
        let responder: Responder = Arc::new(responder);
        let requests: Arc<Mutex<Vec<Recorded>>> = Arc::default();
        let log = requests.clone();
        let app = axum::Router::new().fallback(move |request: Request| {
            let (responder, log) = (responder.clone(), log.clone());
            async move {
                let (parts, body) = request.into_parts();
                let body = axum::body::to_bytes(body, 1 << 20)
                    .await
                    .unwrap_or_default();
                let recorded = Recorded {
                    path: parts.uri.path().to_owned(),
                    query: parts
                        .uri
                        .query()
                        .map(|q| {
                            url::form_urlencoded::parse(q.as_bytes())
                                .into_owned()
                                .collect()
                        })
                        .unwrap_or_default(),
                    headers: parts.headers,
                    body,
                };
                log.lock().unwrap().push(recorded.clone());
                responder(&recorded)
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self { url, requests }
    }

    /// A stub answering `status` with the JSON `body` to every request.
    pub(crate) async fn json(status: StatusCode, body: Value) -> Self {
        Self::start(move |_| (status, axum::Json(body.clone())).into_response()).await
    }

    pub(crate) fn received(&self) -> Vec<Recorded> {
        self.requests.lock().unwrap().clone()
    }
}

/// Platform layers holding `values`.
pub(crate) fn layers(values: &[(&str, Value)]) -> Layers {
    Layers {
        definitions: definitions(),
        values: values
            .iter()
            .map(|(key, value)| PlatformValue {
                scope: Scope::Platform,
                tier_id: None,
                key: (*key).to_owned(),
                value: value.clone(),
            })
            .collect(),
        ..Layers::default()
    }
}

/// Loaded settings holding `values`.
pub(crate) async fn settings(values: &[(&str, Value)]) -> ObservabilitySettings {
    let source = Arc::new(StaticLayers::new(layers(values)));
    let settings = ObservabilitySettings::new(Settings::new(source, fallback_registry()));
    settings.settings().load().await.unwrap();
    settings
}
