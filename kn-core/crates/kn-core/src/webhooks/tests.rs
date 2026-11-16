#![allow(clippy::unwrap_used)]

use axum::body::to_bytes;
use axum::http::StatusCode;

use super::*;

async fn parts(response: Response) -> (StatusCode, Vec<(String, String)>, Value) {
    let status = response.status();
    let mut headers: Vec<(String, String)> = response
        .headers()
        .iter()
        .map(|(name, value)| (name.as_str().to_owned(), value.to_str().unwrap().to_owned()))
        .collect();
    headers.sort();
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, headers, serde_json::from_slice(&body).unwrap())
}

/// C11: each status answers one problem document with only `type`, `title` and `status`, the
/// reason phrase as its title; a `401` carries the Standard Webhooks challenge.
#[tokio::test]
async fn problem_documents_hold_only_type_title_and_status() {
    for (status, title) in [
        (StatusCode::UNAUTHORIZED, "Unauthorized"),
        (StatusCode::PAYLOAD_TOO_LARGE, "Content Too Large"),
        (StatusCode::UNSUPPORTED_MEDIA_TYPE, "Unsupported Media Type"),
        (StatusCode::SERVICE_UNAVAILABLE, "Service Unavailable"),
    ] {
        let (answered, headers, body) = parts(problem(status, None)).await;
        assert_eq!(answered, status);
        assert_eq!(
            body,
            json!({"type": "about:blank", "title": title, "status": status.as_u16()})
        );
        assert!(headers.contains(&("content-type".into(), "application/problem+json".into())));
        let challenge = ("www-authenticate".to_owned(), "StandardWebhooks".to_owned());
        assert_eq!(
            headers.contains(&challenge),
            status == StatusCode::UNAUTHORIZED,
            "{status}"
        );
        assert_eq!(
            parts(problem(status, None)).await.1,
            headers,
            "the same headers each time"
        );
    }
    let errors = [(String::new(), "type")];
    let (_, _, body) = parts(problem(StatusCode::BAD_REQUEST, Some(&errors))).await;
    assert_eq!(
        body,
        json!({"type": "about:blank", "title": "Bad Request", "status": 400,
            "errors": [{"pointer": "", "code": "type"}]})
    );
}

/// C11: the body-limit layer's `413` on a hook path is the receiver's own.
#[tokio::test]
async fn the_layers_413_on_a_hook_path_is_the_receivers() {
    assert!(is_hook_path("/acme/hooks/orders"));
    assert!(is_hook_path("/acme/hooks/a/b"));
    assert!(!is_hook_path("/acme/api/hooks"));
    assert!(!is_hook_path("/hooks/orders"));
    assert!(!is_hook_path("//hooks/orders"));
    let (layer, layer_headers, layer_body) = parts(too_large()).await;
    let (own, own_headers, own_body) = parts(problem(StatusCode::PAYLOAD_TOO_LARGE, None)).await;
    assert_eq!((layer, layer_headers, layer_body), (own, own_headers, own_body));
}

/// C13: the counter's outcomes are the spec's labels.
#[test]
fn outcomes_are_the_counters_labels() {
    let labels: Vec<&str> = [
        Outcome::Accepted,
        Outcome::Replayed,
        Outcome::Unauthenticated,
        Outcome::Invalid,
        Outcome::TooLarge,
        Outcome::UnsupportedType,
        Outcome::RunAsInactive,
        Outcome::QueueFull,
        Outcome::Busy,
        Outcome::SecretUnavailable,
    ]
    .into_iter()
    .map(Outcome::label)
    .collect();
    assert_eq!(
        labels,
        [
            "accepted",
            "replayed",
            "unauthenticated",
            "invalid",
            "too_large",
            "unsupported_type",
            "run_as_inactive",
            "queue_full",
            "busy",
            "secret_unavailable"
        ]
    );
}
