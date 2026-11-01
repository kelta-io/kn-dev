//! Upstream calls: plain HTTP/1.1, no redirect following, every call under one timeout that
//! covers connecting, the answer's head and its whole body (rule 8). Bodies are buffered: the
//! test stack's requests and answers are small.

use std::time::Duration;

use bytes::Bytes;
use http::{HeaderValue, Request, StatusCode, header};
use http_body_util::{BodyExt as _, Full, Limited};
use hyper_util::client::legacy::Client as HyperClient;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;

use crate::config::{InternalToken, UpstreamBase};

/// The largest answer the edge buffers.
pub const MAX_ANSWER_BYTES: usize = 32 * 1024 * 1024;

/// The HTTP client: `http://` only.
pub type Client = HyperClient<HttpConnector, Full<Bytes>>;

/// A client whose connect timeout is `timeout`.
pub fn client(timeout: Duration) -> Client {
    let mut connector = HttpConnector::new();
    connector.set_connect_timeout(Some(timeout));
    connector.set_nodelay(true);
    HyperClient::builder(TokioExecutor::new()).build(connector)
}

/// A whole upstream answer.
#[derive(Debug)]
pub struct Answer {
    /// Status, version and headers.
    pub head: http::response::Parts,
    /// The body.
    pub body: Bytes,
}

/// Why an upstream call failed. The text is for logs only; no answer carries it.
#[derive(Debug)]
pub enum CallError {
    /// No complete answer within the timeout.
    Timeout,
    /// Connection refused or reset, a protocol error, or an answer over [`MAX_ANSWER_BYTES`].
    Failed(String),
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Timeout => f.write_str("timed out"),
            Self::Failed(reason) => f.write_str(reason),
        }
    }
}

/// Sends `request` and buffers the answer, all within `timeout`.
pub async fn send(client: &Client, request: Request<Full<Bytes>>, timeout: Duration) -> Result<Answer, CallError> {
    let call = async {
        let response = client
            .request(request)
            .await
            .map_err(|e| CallError::Failed(format!("request failed: {e}")))?;
        let (head, body) = response.into_parts();
        let body = Limited::new(body, MAX_ANSWER_BYTES)
            .collect()
            .await
            .map_err(|e| CallError::Failed(format!("answer body failed: {e}")))?
            .to_bytes();
        Ok(Answer { head, body })
    };
    tokio::time::timeout(timeout, call)
        .await
        .unwrap_or(Err(CallError::Timeout))
}

/// `GET {base}{path}` with `Authorization: Bearer <internal token>`; the body of a `200`.
pub async fn get_internal(
    client: &Client,
    base: &UpstreamBase,
    path: &str,
    token: &InternalToken,
    timeout: Duration,
) -> Result<Bytes, CallError> {
    let uri = base.uri(path).map_err(|e| CallError::Failed(format!("bad URI: {e}")))?;
    let authorization = HeaderValue::from_str(&format!("Bearer {}", token.expose()))
        .map_err(|_| CallError::Failed("the internal token is not a header value".to_owned()))?;
    let request = Request::get(uri)
        .header(header::AUTHORIZATION, authorization)
        .header(header::ACCEPT, "application/json")
        .body(Full::new(Bytes::new()))
        .map_err(|e| CallError::Failed(format!("bad request: {e}")))?;
    let answer = send(client, request, timeout).await?;
    if answer.head.status != StatusCode::OK {
        return Err(CallError::Failed(format!("{path} answered {}", answer.head.status)));
    }
    Ok(answer.body)
}
