//! A route call through the SDK in process (tests only): `TestPlatform` signs an installed native
//! call of the route `mcp` (kn-dev spec p5/14 C2, C3) to the module's router, and the module's
//! platform API is a local server that answers every request with an empty list after `delay`,
//! so a test sees what the SDK does while a tool call waits on the platform (C8, C18).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use axum::Router;
use bytes::Bytes;
use futures::future::BoxFuture;
use http::{HeaderName, HeaderValue, Method};
use kn_module::Module;
use kn_module::installs::{KeyRefresh, TenantCheck, TenantCheckError};
use kn_module::testing::{Answer, CallOptions, Target, TestPlatform};
use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use uuid::Uuid;

struct Active;

impl TenantCheck for Active {
    fn active(&self, _tenant_id: Uuid) -> BoxFuture<'_, Result<bool, TenantCheckError>> {
        Box::pin(std::future::ready(Ok(true)))
    }
}

/// The module, its signing platform and the slow API's request count.
pub(crate) struct Harness {
    pub(crate) platform: TestPlatform,
    pub(crate) router: Router,
    pub(crate) api_requests: Arc<AtomicUsize>,
    /// The module's in-flight limiter (kn-dev spec p8/21).
    pub(crate) in_flight: kn_module::InFlight,
    _limits: tokio::sync::watch::Sender<kn_module::InFlightLimits>,
    _keys: kn_module::installs::KeyRefreshSender,
}

impl Harness {
    /// kn-mcp with `KN_MODULE_SSE_KEEPALIVE_MS` `keepalive_ms`, its API answering after `delay`.
    pub(crate) async fn start(keepalive_ms: u64, delay: Duration) -> Self {
        Self::start_limited(
            keepalive_ms,
            delay,
            crate::settings::default_in_flight_limits(),
        )
        .await
    }

    /// [`Harness::start`] with the process bounds `limits` (kn-dev spec p8/21 R7).
    pub(crate) async fn start_limited(
        keepalive_ms: u64,
        delay: Duration,
        limits: kn_module::InFlightLimits,
    ) -> Self {
        let (limits, receiver) = tokio::sync::watch::channel(limits);
        let in_flight = kn_module::InFlight::new(receiver);
        let api_requests = Arc::new(AtomicUsize::new(0));
        let counted = api_requests.clone();
        let api = Router::new().fallback(move || {
            let counted = counted.clone();
            async move {
                counted.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(delay).await;
                (
                    [(http::header::CONTENT_TYPE, "application/vnd.api+json")],
                    r#"{"data":[],"links":{}}"#,
                )
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api_base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let _ = axum::serve(listener, api).await;
        });
        let platform = TestPlatform::start_native(crate::config::MODULE_ID).await;
        let dir = std::env::temp_dir().join(format!("kn-mcp-route-{}", Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        let token_file = dir.join("internal-token");
        let native = platform
            .native_config(crate::config::MODULE_ID, &token_file)
            .unwrap();
        drop(native); // writes the token file
        use kn_module::config::*;
        let config = ModuleConfig::from_vars([
            (ISSUER_VAR.to_owned(), platform.issuer().to_owned()),
            (
                NATIVE_ID_VAR.to_owned(),
                crate::config::MODULE_ID.to_owned(),
            ),
            (JWKS_URL_VAR.to_owned(), platform.internal_jwks_url()),
            (
                JWKS_TOKEN_FILE_VAR.to_owned(),
                token_file.display().to_string(),
            ),
            (API_BASE_VAR.to_owned(), api_base),
            (SSE_KEEPALIVE_MS_VAR.to_owned(), keepalive_ms.to_string()),
        ])
        .unwrap();
        let (keys, refresh) = KeyRefresh::channel();
        platform.set_module(crate::config::MODULE_ID, crate::package::version());
        let module = crate::transport::Mcp::new(&crate::package::version())
            .with_in_flight(in_flight.clone())
            .register(Module::builder(config, crate::package::version_files()))
            .tenant_check(Active)
            .key_refresh(refresh)
            .build()
            .unwrap();
        Self {
            platform,
            router: module.router(),
            api_requests,
            in_flight,
            _limits: limits,
            _keys: keys,
        }
    }

    /// `POST /` of `body` as the caller with `headers` (beside `Accept`) and the signed
    /// `route.settings` `settings` (kn-dev spec p8/12).
    pub(crate) async fn post_with(
        &self,
        body: &Value,
        headers: &[(&'static str, &'static str)],
        settings: serde_json::Map<String, Value>,
    ) -> Answer {
        let options = CallOptions {
            acts_for: true,
            installed_native: true,
            settings,
            ..CallOptions::default()
        };
        let mut call = self
            .platform
            .route_call(
                crate::servers::Address::User.route(),
                Method::POST,
                "/",
                Some((Bytes::from(body.to_string()), "application/json")),
                &options,
            )
            .header(
                HeaderName::from_static("accept"),
                HeaderValue::from_static("application/json, text/event-stream"),
            );
        for (name, value) in headers {
            call = call.header(
                HeaderName::from_static(name),
                HeaderValue::from_static(value),
            );
        }
        self.platform
            .send(Target::Router(self.router.clone()), &call)
            .await
            .unwrap()
    }

    /// `POST /` of the JSON-RPC message `body` as the caller, `route.deadline` `deadline_ms`.
    pub(crate) async fn post(&self, body: &Value, deadline_ms: Option<i64>) -> Answer {
        let options = CallOptions {
            acts_for: true,
            installed_native: true,
            route_deadline: deadline_ms,
            ..CallOptions::default()
        };
        let call = self
            .platform
            .route_call(
                crate::servers::Address::User.route(),
                Method::POST,
                "/",
                Some((Bytes::from(body.to_string()), "application/json")),
                &options,
            )
            .header(
                HeaderName::from_static("accept"),
                HeaderValue::from_static("application/json, text/event-stream"),
            )
            .header(
                HeaderName::from_static("mcp-protocol-version"),
                HeaderValue::from_static("2025-11-25"),
            );
        self.platform
            .send(Target::Router(self.router.clone()), &call)
            .await
            .unwrap()
    }

    /// `POST /` of `body` (a 2025 request) as the user `user` (`caller.sub`), with the signed
    /// `route.settings` `settings` and `route.deadline` `deadline_ms`.
    pub(crate) async fn post_as(
        &self,
        body: &Value,
        user: &str,
        settings: serde_json::Map<String, Value>,
        deadline_ms: Option<i64>,
    ) -> Answer {
        let options = CallOptions {
            acts_for: true,
            installed_native: true,
            settings,
            route_deadline: deadline_ms,
            caller: Some(kn_jose::call::Caller {
                sub: user.to_owned(),
                user_type: "INTERNAL".to_owned(),
                source: None,
                via: None,
                nid: None,
                aid: None,
            }),
            ..CallOptions::default()
        };
        let call = self
            .platform
            .route_call(
                crate::servers::Address::User.route(),
                Method::POST,
                "/",
                Some((Bytes::from(body.to_string()), "application/json")),
                &options,
            )
            .header(
                HeaderName::from_static("accept"),
                HeaderValue::from_static("application/json, text/event-stream"),
            )
            .header(
                HeaderName::from_static("mcp-protocol-version"),
                HeaderValue::from_static("2025-11-25"),
            );
        self.platform
            .send(Target::Router(self.router.clone()), &call)
            .await
            .unwrap()
    }

    /// The platform API requests so far.
    pub(crate) fn api_requests(&self) -> usize {
        self.api_requests.load(Ordering::SeqCst)
    }
}

/// The `data:` of the answer's `message` event, as JSON.
pub(crate) fn message_of(answer: &Answer) -> Value {
    let text = std::str::from_utf8(&answer.body).unwrap();
    let data = text
        .lines()
        .find_map(|line| line.strip_prefix("data: "))
        .unwrap_or_else(|| panic!("no data line in {text:?}"));
    serde_json::from_str(data).unwrap()
}

/// The `data:` of every `message` event of the answer, as JSON.
pub(crate) fn messages_of(answer: &Answer) -> Vec<Value> {
    let text = std::str::from_utf8(&answer.body).unwrap();
    text.lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .map(|data| serde_json::from_str(data).unwrap())
        .collect()
}
