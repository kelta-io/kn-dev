//! The one port every GitHub call goes through (spec p3/15 C13, R7). kn-core implements
//! [`Transport`] over `kn-egress` (private addresses refused, TLS verified, no redirect followed,
//! the timeout and the body cap enforced); tests implement it in memory ([`crate::testing`]).
//! Neither a request's nor an answer's `Debug` shows a header value or a body.

use std::fmt;
use std::time::Duration;

use bytes::Bytes;
use futures::future::BoxFuture;
use http::{HeaderMap, Method, StatusCode};
use url::Url;

use crate::Code;

/// One HTTP request, built only by [`crate::client::Client`].
#[derive(Clone)]
pub struct HttpRequest {
    /// The method.
    pub method: Method,
    /// The URL: `<apiBaseUrl>/repos/<owner>/<name>/…`.
    pub url: Url,
    /// The headers; `authorization` is marked sensitive.
    pub headers: HeaderMap,
    /// The JSON body of a write.
    pub body: Option<Bytes>,
}

impl fmt::Debug for HttpRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpRequest")
            .field("method", &self.method)
            .field("url", &self.url.as_str())
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .field("body_bytes", &self.body.as_ref().map(Bytes::len))
            .finish()
    }
}

/// One answer, with its body read up to the cap.
#[derive(Clone)]
pub struct HttpResponse {
    /// The status.
    pub status: StatusCode,
    /// The headers.
    pub headers: HeaderMap,
    /// The body.
    pub body: Bytes,
}

impl fmt::Debug for HttpResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpResponse")
            .field("status", &self.status)
            .field("body_bytes", &self.body.len())
            .finish_non_exhaustive()
    }
}

/// Why a call has no answer; mirrors `kn_egress::EgressError`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportError {
    /// The guard refused the destination.
    Blocked,
    /// No address, or no connection.
    Unreachable,
    /// Past the call's timeout.
    Timeout,
    /// The TLS handshake or the certificate failed.
    Tls,
    /// A body over the cap.
    TooLarge,
    /// Not HTTP the client can read.
    Protocol,
    /// The request could not be built.
    Request,
}

impl TransportError {
    /// The failure code (C11): as `kn_egress::EgressError::code`.
    pub const fn code(self) -> Code {
        match self {
            Self::Blocked => Code::DestinationBlocked,
            Self::Unreachable => Code::Unreachable,
            Self::Timeout => Code::Timeout,
            Self::Tls => Code::TlsFailed,
            Self::TooLarge | Self::Protocol | Self::Request => Code::UnexpectedAnswer,
        }
    }
}

/// Sends one request and reads its answer: no redirect followed, at most `max_body` body bytes
/// (else [`TransportError::TooLarge`]), within `timeout` for connect and answer.
pub trait Transport: Send + Sync {
    /// Sends `request`.
    fn send<'a>(
        &'a self,
        request: HttpRequest,
        max_body: usize,
        timeout: Duration,
    ) -> BoxFuture<'a, Result<HttpResponse, TransportError>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_errors_map_as_egress_errors() {
        assert_eq!(TransportError::Blocked.code(), Code::DestinationBlocked);
        assert_eq!(TransportError::Unreachable.code(), Code::Unreachable);
        assert_eq!(TransportError::Timeout.code(), Code::Timeout);
        assert_eq!(TransportError::Tls.code(), Code::TlsFailed);
        for other in [
            TransportError::TooLarge,
            TransportError::Protocol,
            TransportError::Request,
        ] {
            assert_eq!(other.code(), Code::UnexpectedAnswer);
        }
    }
}
