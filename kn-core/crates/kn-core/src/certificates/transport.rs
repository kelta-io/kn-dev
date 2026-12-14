//! The ACME client's transport in a process: kn-egress with the platform's `net.egress.*`
//! policy and the ACME roots (webpki plus `KN_DOMAINS_ACME_CA_FILE`), no redirect, no proxy, the
//! connect and total timeouts of `domains.acme.http-timeout-ms` and a body cap (rule 8, R15). The
//! client itself refuses any URL off the directory's origin before a request is made.

use std::sync::Arc;
use std::time::Duration;

use core_tenancy::domains::acme::{HttpRequest, HttpResponse, MAX_BODY, Method, Transport, TransportError};
use futures::future::BoxFuture;
use http::header::{ACCEPT, CONTENT_TYPE, HeaderValue, LOCATION, RETRY_AFTER};
use kn_egress::{Egress, EgressError, Limits, Policy, Request};
use kn_settings::Settings;
use url::Url;

const ALLOWED_PORTS: &str = "net.egress.allowed-ports";
const ALLOWED_HOSTS: &str = "net.egress.allowed-hosts";
const DENIED_CIDRS: &str = "net.egress.denied-cidrs";

/// kn-egress as the ACME transport.
pub struct EgressTransport {
    egress: Arc<Egress>,
    settings: Settings,
}

impl std::fmt::Debug for EgressTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EgressTransport").finish_non_exhaustive()
    }
}

impl EgressTransport {
    /// The transport over `roots`.
    pub fn new(roots: &kn_egress::Roots, settings: Settings) -> Result<Self, String> {
        let egress = Egress::new(roots).map_err(|e| format!("the ACME client's TLS: {e}"))?;
        Ok(Self {
            egress: Arc::new(egress),
            settings,
        })
    }

    fn policy(&self) -> Option<Policy> {
        let view = self.settings.platform();
        let ports: Vec<u16> = view.get(ALLOWED_PORTS).ok()?;
        let hosts: Vec<String> = view.get(ALLOWED_HOSTS).unwrap_or_default();
        let cidrs: Vec<String> = view.get(DENIED_CIDRS).ok()?;
        Policy::new(&ports, &hosts, &cidrs).ok()
    }

    fn timeout(&self) -> Duration {
        Duration::from_millis(super::http_timeout_ms(&self.settings.platform()))
    }
}

impl Transport for EgressTransport {
    fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, TransportError>> {
        Box::pin(async move {
            let policy = self
                .policy()
                .ok_or_else(|| TransportError::Failed("the egress policy is not readable".to_owned()))?;
            let url = Url::parse(&request.url).map_err(|_| TransportError::Failed("not a URL".to_owned()))?;
            let method = match request.method {
                Method::Get => http::Method::GET,
                Method::Head => http::Method::HEAD,
                Method::Post => http::Method::POST,
            };
            let mut outbound = Request::new(method, url);
            if let Some(accept) = request.accept {
                outbound = outbound.header(ACCEPT, HeaderValue::from_static(accept));
            }
            if let Some(body) = request.body {
                outbound = outbound
                    .header(CONTENT_TYPE, HeaderValue::from_static("application/jose+json"))
                    .body(body);
            }
            let timeout = self.timeout();
            let limits = Limits {
                connect: timeout,
                total: timeout,
                max_body: MAX_BODY,
            };
            let answer = self.egress.send(&policy, outbound, limits).await.map_err(|e| match e {
                EgressError::Timeout => TransportError::Timeout,
                other => TransportError::Failed(other.code().to_owned()),
            })?;
            let header = |name| {
                answer
                    .headers
                    .get(name)
                    .and_then(|v: &HeaderValue| v.to_str().ok())
                    .map(str::to_owned)
            };
            Ok(HttpResponse {
                status: answer.status.as_u16(),
                location: header(LOCATION),
                nonce: header(http::HeaderName::from_static("replay-nonce")),
                retry_after: header(RETRY_AFTER).and_then(|v| v.parse().ok()),
                body: answer.body.to_vec(),
            })
        })
    }
}
