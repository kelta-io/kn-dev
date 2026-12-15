//! The ACME client's transport in a process: kn-egress with the platform's `net.egress.*`
//! policy and the ACME roots (webpki plus `KN_DOMAINS_ACME_CA_FILE`), no redirect, no proxy, the
//! connect and total timeouts of `domains.acme.http-timeout-ms` and a body cap (rule 8, R15). Every
//! request names the client in `User-Agent` (RFC 8555 §6.1). The client itself refuses any URL off
//! the directory's origin before a request is made.

use std::sync::Arc;
use std::time::Duration;

use core_tenancy::domains::acme::{HttpRequest, HttpResponse, MAX_BODY, Method, Transport, TransportError};
use futures::future::BoxFuture;
use http::header::{ACCEPT, CONTENT_TYPE, HeaderValue, LOCATION, RETRY_AFTER, USER_AGENT};
use kn_egress::{Egress, EgressError, Limits, Policy, Request};
use kn_settings::Settings;
use url::Url;

const ALLOWED_PORTS: &str = "net.egress.allowed-ports";
const ALLOWED_HOSTS: &str = "net.egress.allowed-hosts";
const DENIED_CIDRS: &str = "net.egress.denied-cidrs";

/// The `User-Agent` of every ACME request: a CA refuses one without (RFC 8555 §6.1).
const AGENT: &str = "kelta-next-acme";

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
            let mut outbound = Request::new(method, url).header(USER_AGENT, HeaderValue::from_static(AGENT));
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

#[cfg(test)]
mod tests {
    use kn_settings::testing::StaticLayers;
    use kn_settings::{PlatformValue, Scope};
    use serde_json::json;

    use super::*;
    use crate::testing::{TEST_CA, https_server};

    /// RFC 8555 §6.1: every request the client sends, of each method it uses, names it.
    #[tokio::test]
    async fn every_request_carries_a_user_agent() {
        let (port, heads) =
            https_server("HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_owned()).await;
        let mut layers = core_settings::definitions::fallback_registry().to_layers(&[]);
        for (key, value) in [
            (ALLOWED_PORTS, json!([port])),
            (ALLOWED_HOSTS, json!([format!("localhost:{port}")])),
        ] {
            layers.values.retain(|v| v.key != key);
            layers.values.push(PlatformValue {
                scope: Scope::Platform,
                tier_id: None,
                key: key.to_owned(),
                value,
            });
        }
        let settings = Settings::new(
            Arc::new(StaticLayers::new(layers)),
            core_settings::definitions::fallback_registry(),
        );
        settings.load().await.unwrap();
        let roots = kn_egress::Roots::with_extra_pem(TEST_CA).unwrap();
        let transport = EgressTransport::new(&roots, settings).unwrap();

        for (method, body) in [
            (Method::Get, None),
            (Method::Head, None),
            (Method::Post, Some(b"{}".to_vec())),
        ] {
            let request = HttpRequest {
                method,
                url: format!("https://localhost:{port}/acme"),
                body,
                accept: None,
            };
            assert_eq!(transport.send(request).await.unwrap().status, 200, "{method:?}");
        }

        let heads = heads.lock().unwrap();
        assert_eq!(heads.len(), 3);
        for head in heads.iter() {
            assert!(
                head.to_ascii_lowercase()
                    .contains(&format!("\r\nuser-agent: {AGENT}\r\n")),
                "{head}"
            );
        }
    }
}
