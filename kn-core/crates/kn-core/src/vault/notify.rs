//! The `smtp-login` test's call to kn-notify (spec p3/05 C17): `POST
//! /internal/notify/credential-tests` on kn-notify's internal listener (the loopback listener in
//! the all-in-one `kn`, `KN_NOTIFY_INTERNAL_URL` in a split install), with the internal token,
//! the credential's properties and opened secret (kn-protocol `notify-credential-test.v1`), and
//! an enforced timeout (rule 8): the test's own `timeoutMs` plus [`SLACK`]. No redirect is
//! followed and at most [`MAX_ANSWER`] bytes are read. Any transport failure, timeout, status
//! other than `200` or malformed answer is [`Unavailable`]: the test answers `503` and no row is
//! recorded. The request body holds the secret: it is built here, sent, and dropped.

use std::time::Duration;

use core_vault::SecretValue;
use kn_config::Secret;
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;

use super::credential_test::Outcome;

/// kn-notify's route.
pub(crate) const PATH: &str = "/internal/notify/credential-tests";

/// Time beyond the test's own timeout for kn-notify to answer.
pub(crate) const SLACK: Duration = Duration::from_secs(5);

/// The most answer bytes read: the answer has three short members.
const MAX_ANSWER: usize = 4096;

/// kn-notify could not run the test.
#[derive(Clone, Copy, Debug, thiserror::Error)]
#[error("kn-notify's credential test is unavailable")]
pub(crate) struct Unavailable;

/// The client of kn-notify's internal credential-test route.
#[derive(Clone)]
pub(crate) struct Client {
    http: reqwest::Client,
    endpoint: Url,
    token: Secret<String>,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NotifyClient")
            .field("endpoint", &self.endpoint.as_str())
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Answer {
    status: String,
    code: String,
    #[allow(dead_code)] // core measures its own duration
    duration_ms: u64,
}

impl Client {
    /// The client of `base` (kn-notify's internal listener), sending `token`.
    pub(crate) fn new(base: &Url, token: Secret<String>) -> Result<Self, Unavailable> {
        Ok(Self {
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|_| Unavailable)?,
            endpoint: base.join(PATH).map_err(|_| Unavailable)?,
            token,
        })
    }

    /// Runs the `smtp-login` test of `properties` and `secret` within `timeout_ms`.
    pub(crate) async fn test(
        &self,
        properties: &Value,
        secret: &SecretValue,
        timeout_ms: u64,
    ) -> Result<Outcome, Unavailable> {
        let body = json!({
            "credentialType": "smtp-login",
            "properties": {
                "host": properties.get("host").cloned().unwrap_or(Value::Null),
                "username": properties.get("username").cloned().unwrap_or(Value::Null),
            },
            "secret": { "password": secret.expose().get("password").cloned().unwrap_or(Value::Null) },
            "timeoutMs": timeout_ms,
        });
        let bytes = Secret::new(body.to_string().into_bytes());
        drop(body);
        let call = async {
            let mut response = self
                .http
                .post(self.endpoint.clone())
                .header("authorization", format!("Bearer {}", self.token.expose()))
                .header("content-type", "application/json")
                .header("cache-control", "no-store")
                .body(bytes.expose().clone())
                .send()
                .await
                .map_err(|_| Unavailable)?;
            if response.status().as_u16() != 200 {
                return Err(Unavailable);
            }
            let mut read = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|_| Unavailable)? {
                if read.len() + chunk.len() > MAX_ANSWER {
                    return Err(Unavailable);
                }
                read.extend_from_slice(&chunk);
            }
            let answer: Answer = serde_json::from_slice(&read).map_err(|_| Unavailable)?;
            let code = super::credential_test::known_code(&answer.code);
            let expected = if code == "OK" { "PASSED" } else { "FAILED" };
            if answer.status != expected {
                return Err(Unavailable);
            }
            Ok(Outcome::of(code))
        };
        let limit = Duration::from_millis(timeout_ms) + SLACK;
        let outcome = tokio::time::timeout(limit, call).await.map_err(|_| Unavailable)??;
        drop(bytes);
        Ok(outcome)
    }
}
