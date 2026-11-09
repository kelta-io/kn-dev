//! The `github-token` test (spec p3/05 C17): `GET {apiBaseUrl}/repos/{repository}` with
//! `Authorization: Bearer <token>` through [`kn_egress`], under the `net.egress.*` policy and
//! `vault.test.timeout-ms`. `PASSED` on a `200` whose `permissions.push` is `true`,
//! `INSUFFICIENT_ACCESS` when it is `false`, `REJECTED` on `401`/`403`, the guard's code on a
//! refused or failed call, else `UNEXPECTED_ANSWER`. The answer's body is read only for
//! `permissions.push` and dropped: it is untrusted and may echo the token (C16).

use std::time::Duration;

use axum::http::{HeaderName, HeaderValue, StatusCode};
use core_vault::SecretValue;
use kn_egress::{Egress, Limits, Policy, Request};
use serde_json::Value;
use url::Url;

use super::credential_test::Outcome;

/// The most body bytes read: a repository answer is a few KiB.
const MAX_BODY: usize = 1 << 20;

/// The `User-Agent` GitHub requires.
const USER_AGENT: &str = "kelta-next-credential-test";

/// The URL the test calls, from the credential's properties; `None` when they do not form one
/// (the type's schema makes that impossible for a stored credential).
pub(crate) fn url(properties: &Value) -> Option<Url> {
    let base = properties.get("apiBaseUrl").and_then(Value::as_str)?;
    let repository = properties.get("repository").and_then(Value::as_str)?;
    let (owner, name) = repository.split_once('/')?;
    let mut url = Url::parse(base.trim_end_matches('/')).ok()?;
    url.path_segments_mut()
        .ok()?
        .pop_if_empty()
        .extend(["repos", owner, name]);
    Some(url)
}

/// Classifies the destination's answer (C16, C17): never its text.
pub(crate) fn classify(status: StatusCode, body: &[u8]) -> &'static str {
    match status {
        StatusCode::OK => {
            let push = serde_json::from_slice::<Value>(body)
                .ok()
                .and_then(|answer| answer.pointer("/permissions/push").and_then(Value::as_bool));
            match push {
                Some(true) => "OK",
                Some(false) => "INSUFFICIENT_ACCESS",
                None => "UNEXPECTED_ANSWER",
            }
        }
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => "REJECTED",
        _ => "UNEXPECTED_ANSWER",
    }
}

/// Runs the test. Every failure is a code; nothing here returns the body or the token.
pub(crate) async fn test(
    egress: &Egress,
    policy: &Policy,
    properties: &Value,
    secret: &SecretValue,
    timeout: Duration,
) -> Outcome {
    let Some(url) = url(properties) else {
        return Outcome::of("UNEXPECTED_ANSWER");
    };
    let Some(token) = secret.expose().get("token").and_then(Value::as_str) else {
        return Outcome::of("SECRET_UNAVAILABLE");
    };
    let request = match Request::get(url).bearer(token) {
        Ok(request) => request
            .header(
                HeaderName::from_static("accept"),
                HeaderValue::from_static("application/vnd.github+json"),
            )
            .header(
                HeaderName::from_static("user-agent"),
                HeaderValue::from_static(USER_AGENT),
            ),
        // A token that is no header value cannot be sent: the destination never saw it.
        Err(_) => return Outcome::of("SECRET_UNAVAILABLE"),
    };
    let limits = Limits {
        connect: timeout,
        total: timeout,
        max_body: MAX_BODY,
    };
    match egress.send(policy, request, limits).await {
        Ok(answer) => Outcome {
            code: classify(answer.status, &answer.body),
            http_status: Some(answer.status.as_u16()),
        },
        Err(error) => Outcome::of(error.code()),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    #[test]
    fn the_url_is_the_repository_under_the_base() {
        let first = url(&json!({"apiBaseUrl": "https://api.example.test/v3/", "repository": "acme/site"})).unwrap();
        assert_eq!(first.as_str(), "https://api.example.test/v3/repos/acme/site");
        let second = url(&json!({"apiBaseUrl": "https://api.github.com", "repository": "a/b"})).unwrap();
        assert_eq!(second.as_str(), "https://api.github.com/repos/a/b");
    }

    #[test]
    fn answers_are_classified_without_their_text() {
        let push = |value: bool| json!({"permissions": {"push": value}}).to_string();
        assert_eq!(classify(StatusCode::OK, push(true).as_bytes()), "OK");
        assert_eq!(classify(StatusCode::OK, push(false).as_bytes()), "INSUFFICIENT_ACCESS");
        assert_eq!(classify(StatusCode::OK, b"not json"), "UNEXPECTED_ANSWER");
        assert_eq!(classify(StatusCode::UNAUTHORIZED, b""), "REJECTED");
        assert_eq!(classify(StatusCode::FORBIDDEN, b""), "REJECTED");
        assert_eq!(classify(StatusCode::NOT_FOUND, b""), "UNEXPECTED_ANSWER");
        assert_eq!(classify(StatusCode::FOUND, b""), "UNEXPECTED_ANSWER");
    }
}
