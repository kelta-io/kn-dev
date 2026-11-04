//! Exact-byte Notify intake. No template lookup, request reconstruction, credential logging,
//! database access or automatic HTTP redirect is performed here.
use std::time::Duration;

use kn_config::Secret;
use serde::Deserialize;
use url::Url;
use uuid::Uuid;

use super::crypto::FrozenRequest;

/// Every failure is ambiguous/retryable until the same idempotency key receives a confirmed
/// durable Notify identity. Error bodies may contain caller content and are never retained.
#[derive(Clone, Copy, Debug, thiserror::Error)]
#[error("identity notification acceptance unavailable")]
pub struct Unavailable;

/// Authenticated internal intake, reusing the platform internal-token trust boundary.
pub struct Client {
    http: reqwest::Client,
    endpoint: Url,
    token: Secret<String>,
}
impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("IdentityNotifyClient(<redacted>)")
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Summary {
    id: Uuid,
    status: String,
    locale: String,
    replayed: bool,
}
impl Client {
    /// Creates a client without following redirects, which could disclose sealed payload
    /// plaintext or the internal token to a location selected by a dependency response.
    pub fn new(base: Url, token: Secret<String>) -> Result<Self, Unavailable> {
        if !matches!(base.scheme(), "http" | "https")
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
        {
            return Err(Unavailable);
        }
        Ok(Self {
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|_| Unavailable)?,
            endpoint: base.join("/internal/notify/send").map_err(|_| Unavailable)?,
            token,
        })
    }
    /// Sends exactly the originally frozen bytes. A200 replay and201 new enqueue both confirm
    /// logical durable acceptance, regardless of the message's later SMTP status.
    pub async fn accept(&self, request: &FrozenRequest, timeout: Duration) -> Result<Uuid, Unavailable> {
        if timeout.is_zero() {
            return Err(Unavailable);
        }
        let call = async {
            let mut response = self
                .http
                .post(self.endpoint.clone())
                .header("authorization", format!("Bearer {}", self.token.expose()))
                .header("content-type", "application/json")
                .header("cache-control", "no-store")
                .body(request.bytes().to_vec())
                .send()
                .await
                .map_err(|_| Unavailable)?;
            let status = response.status().as_u16();
            if !matches!(status, 200 | 201) {
                return Err(Unavailable);
            }
            // The closed response contains only four short members. Check each chunk before
            // extending so absent/false Content-Length cannot grow an unbounded allocation.
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|_| Unavailable)? {
                if chunk.len() > 4096_usize.saturating_sub(bytes.len()) {
                    return Err(Unavailable);
                }
                bytes.extend_from_slice(&chunk);
            }
            let summary: Summary = serde_json::from_slice(&bytes).map_err(|_| Unavailable)?;
            if summary.id.is_nil()
                || !matches!(summary.status.as_str(), "QUEUED" | "SENDING" | "SENT" | "FAILED")
                || summary.locale.is_empty()
                || summary.locale.len() > 64
                || summary.replayed != (status == 200)
            {
                return Err(Unavailable);
            }
            Ok(summary.id)
        };
        tokio::time::timeout(timeout, call).await.map_err(|_| Unavailable)?
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::delivery::crypto::{Identity, Purpose};
    use std::collections::BTreeMap;
    use tokio::{
        io::{AsyncReadExt as _, AsyncWriteExt as _},
        net::TcpListener,
    };

    fn frozen() -> FrozenRequest {
        let identity = Identity::new(
            Uuid::from_u128(1),
            Uuid::from_u128(2),
            Uuid::from_u128(3),
            None,
            Purpose::PasswordChanged,
        )
        .unwrap();
        FrozenRequest::freeze(
            identity,
            "synthetic@example.test",
            BTreeMap::from([("changedAt", "2026-11-03T00:00:00Z")]),
            65536,
        )
        .unwrap()
    }
    async fn server(status: u16, body: String) -> (Client, tokio::task::JoinHandle<Vec<u8>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut bytes = Vec::new();
            let mut chunk = [0; 1024];
            let header_end = loop {
                let n = socket.read(&mut chunk).await.unwrap();
                assert_ne!(n, 0);
                bytes.extend_from_slice(&chunk[..n]);
                if let Some(end) = bytes.windows(4).position(|v| v == b"\r\n\r\n") {
                    break end + 4;
                }
            };
            let headers = std::str::from_utf8(&bytes[..header_end]).unwrap();
            assert!(headers.starts_with("POST /internal/notify/send HTTP/1.1\r\n"));
            let size: usize = headers
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length: ")
                        .map(str::to_owned)
                })
                .unwrap()
                .parse()
                .unwrap();
            while bytes.len() - header_end < size {
                let n = socket.read(&mut chunk).await.unwrap();
                assert_ne!(n, 0);
                bytes.extend_from_slice(&chunk[..n]);
            }
            let response = format!(
                "HTTP/1.1 {status} Response\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
            bytes[header_end..].to_vec()
        });
        (
            Client::new(base, Secret::new("synthetic-internal-token".to_owned())).unwrap(),
            task,
        )
    }
    #[tokio::test]
    async fn new_and_replayed_acceptance_send_identical_original_bytes() {
        let request = frozen();
        for (status, replayed) in [(201, false), (200, true)] {
            let message = Uuid::from_u128(4);
            let body =
                serde_json::json!({"id":message,"status":"QUEUED","locale":"en-US","replayed":replayed}).to_string();
            let (client, task) = server(status, body).await;
            assert_eq!(client.accept(&request, Duration::from_secs(2)).await.unwrap(), message);
            let received = task.await.unwrap();
            // Keep byte assertions opaque: a failure must not print credential-bearing bodies.
            assert!(received == request.bytes());
        }
    }
    #[tokio::test]
    async fn malformed_oversized_and_dependency_failures_remain_ambiguous() {
        for (status, body) in [
            (201, "{}".to_owned()),
            (200, "{\"id\":null}".to_owned()),
            (201, "x".repeat(4097)),
            (503, "dependency detail must stay private".to_owned()),
        ] {
            let (client, task) = server(status, body).await;
            let error = client.accept(&frozen(), Duration::from_secs(2)).await.unwrap_err();
            assert_eq!(error.to_string(), "identity notification acceptance unavailable");
            task.await.unwrap();
        }
    }
}
