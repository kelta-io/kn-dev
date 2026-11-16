//! The connector's [`Transport`] over `kn-egress` (spec p3/15 C13, R7): the platform's
//! `net.egress.*` policy read at each call (private addresses refused, an allow list for the test
//! stand-in), TLS verified against core's outbound roots, no redirect followed, the call's timeout
//! for connect and answer, and the body cap.

use std::sync::Arc;
use std::time::Duration;

use core_config_git::transport::{HttpRequest, HttpResponse, Transport, TransportError};
use futures::future::BoxFuture;
use kn_egress::{Egress, EgressError, Limits, Request};
use kn_settings::Settings;

use crate::vault::credential_test::policy;

/// The guarded transport of core's connector.
#[derive(Clone)]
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
    /// The transport of `egress`, under the platform's policy in `settings`.
    pub fn new(egress: Arc<Egress>, settings: Settings) -> Self {
        Self { egress, settings }
    }
}

/// `error` as the connector's transport error: the variant of the same name.
fn mapped(error: EgressError) -> TransportError {
    match error {
        EgressError::Blocked(_) => TransportError::Blocked,
        EgressError::Unreachable => TransportError::Unreachable,
        EgressError::Timeout => TransportError::Timeout,
        EgressError::Tls => TransportError::Tls,
        EgressError::TooLarge => TransportError::TooLarge,
        EgressError::Protocol => TransportError::Protocol,
        EgressError::Request => TransportError::Request,
    }
}

impl Transport for EgressTransport {
    fn send<'a>(
        &'a self,
        request: HttpRequest,
        max_body: usize,
        timeout: Duration,
    ) -> BoxFuture<'a, Result<HttpResponse, TransportError>> {
        Box::pin(async move {
            // Unparseable `net.egress.*` values refuse every destination, as the vault's test does.
            let Some(policy) = policy(&self.settings.platform()) else {
                return Err(TransportError::Blocked);
            };
            let HttpRequest {
                method,
                url,
                headers,
                body,
            } = request;
            let mut outbound = Request::new(method, url);
            for (name, value) in &headers {
                outbound = outbound.header(name.clone(), value.clone());
            }
            if let Some(body) = body {
                outbound = outbound.body(body);
            }
            let limits = Limits {
                connect: timeout,
                total: timeout,
                max_body,
            };
            let response = self.egress.send(&policy, outbound, limits).await.map_err(mapped)?;
            Ok(HttpResponse {
                status: response.status,
                headers: response.headers,
                body: response.body,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn egress_errors_keep_their_names() {
        let pairs = [
            (EgressError::Unreachable, TransportError::Unreachable),
            (EgressError::Timeout, TransportError::Timeout),
            (EgressError::Tls, TransportError::Tls),
            (EgressError::TooLarge, TransportError::TooLarge),
            (EgressError::Protocol, TransportError::Protocol),
            (EgressError::Request, TransportError::Request),
        ];
        for (egress, transport) in pairs {
            assert_eq!(mapped(egress), transport);
            assert_eq!(transport.code().as_str(), egress.code());
        }
    }
}
