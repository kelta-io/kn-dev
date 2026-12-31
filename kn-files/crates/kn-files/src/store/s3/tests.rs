#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use kn_config::Secret;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

fn credentials() -> Credentials {
    Credentials {
        access_key_id: "AKIAIOSFODNN7EXAMPLE".to_owned(),
        secret: Secret::new("wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".to_owned()),
    }
}

fn config(endpoint: &str, path_style: bool) -> S3Config {
    S3Config {
        endpoint: Url::parse(endpoint).unwrap(),
        public_endpoint: Url::parse(endpoint).unwrap(),
        bucket: "examplebucket".to_owned(),
        region: "us-east-1".to_owned(),
        path_style,
        credentials: credentials(),
        connect_timeout: Duration::from_millis(300),
        request_timeout: Duration::from_millis(500),
    }
}

fn at(stamp: &str) -> Timestamp {
    stamp.parse().unwrap()
}

fn query(url: &Url, name: &str) -> Option<String> {
    url.query_pairs()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
}

/// AWS SigV4's S3 presign example through the adapter (virtual-host), and C8's signed headers on
/// an upload link (path-style).
#[test]
fn presign_vectors() {
    let store = S3Store::new(config("https://s3.amazonaws.com", false)).unwrap();
    let key = ObjectKey(String::from("test.txt"));
    let link = store.presign_get(
        &key,
        "text/plain",
        "attachment",
        86_400,
        at("2013-05-24T00:00:00Z"),
    );
    assert_eq!(link.url.host_str(), Some("examplebucket.s3.amazonaws.com"));
    assert_eq!(
        query(&link.url, "response-content-type").as_deref(),
        Some("text/plain")
    );
    assert_eq!(
        query(&link.url, "response-content-disposition").as_deref(),
        Some("attachment")
    );
    assert_eq!(
        query(&link.url, "X-Amz-SignedHeaders").as_deref(),
        Some("host")
    );
    // Without the overrides the signature is AWS's published one.
    let plain = sigv4::presign(
        "GET",
        &object_url(
            &Url::parse("https://s3.amazonaws.com").unwrap(),
            "examplebucket",
            false,
            "test.txt",
        ),
        &[],
        &[],
        &credentials(),
        Scope {
            region: "us-east-1",
            service: SERVICE,
        },
        at("2013-05-24T00:00:00Z"),
        86_400,
    );
    assert_eq!(
        query(&plain, "X-Amz-Signature").as_deref(),
        Some("aeeed9bbccd4d02ee5c0109b86d86835f995330da4c265957d157751f604d404")
    );

    let store = S3Store::new(config("http://minio:9000/", true)).unwrap();
    let digest = checksum_b64(&"ab".repeat(32)).unwrap();
    let upload = store.presign_put(&key, 42, &digest, 300, at("2026-11-20T00:00:00Z"));
    assert_eq!(upload.url.path(), "/examplebucket/test.txt");
    assert_eq!(
        query(&upload.url, "X-Amz-SignedHeaders").as_deref(),
        Some("content-length;content-type;host;if-none-match;x-amz-checksum-sha256")
    );
    assert_eq!(query(&upload.url, "X-Amz-Expires").as_deref(), Some("300"));
    let headers: Vec<(&str, &str)> = upload
        .headers
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    assert_eq!(
        headers,
        [
            ("content-type", "application/octet-stream"),
            ("content-length", "42"),
            ("x-amz-checksum-sha256", digest.as_str()),
            ("if-none-match", "*"),
        ]
    );
    assert_eq!(upload.expires_at, at("2026-11-20T00:05:00Z"));
    assert!(!format!("{upload:?}").contains("minio"));
    assert_eq!(checksum_b64("zz"), None);
}

/// One canned answer per connection; `stall` never answers.
async fn stand_in(answer: &'static str, stall: bool) -> (String, Arc<AtomicUsize>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let seen = Arc::new(AtomicUsize::new(0));
    let counter = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            counter.fetch_add(1, Ordering::Relaxed);
            tokio::spawn(async move {
                let mut buffer = [0_u8; 8192];
                let _ = socket.read(&mut buffer).await;
                if stall {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                } else {
                    let _ = socket.write_all(answer.as_bytes()).await;
                }
            });
        }
    });
    (format!("http://{address}"), seen)
}

const FORBIDDEN: &str = "HTTP/1.1 403 Forbidden\r\nContent-Type: application/xml\r\nContent-Length: 63\r\nConnection: close\r\n\r\n<Error><Code>AccessDenied</Code><Message>no</Message></Error>  ";
const NOT_FOUND: &str = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

#[tokio::test]
async fn a_403_is_an_error_never_missing() {
    let (url, _) = stand_in(FORBIDDEN, false).await;
    let store = S3Store::new(config(&url, true)).unwrap();
    let key = ObjectKey::probe(uuid::Uuid::now_v7());
    let refused = store.head(&key).await.unwrap_err();
    assert!(
        matches!(refused, StoreError::Refused { status: 403, .. }),
        "{refused:?}"
    );
    // A delete answered 403 is not "already gone" either.
    assert!(matches!(
        store.delete(&key).await,
        Err(StoreError::Refused { status: 403, .. })
    ));
    let range = store.get_range(&key, 10, "\"e\"").await.unwrap_err();
    assert!(
        matches!(range, StoreError::Refused { status: 403, ref code } if code == "AccessDenied"),
        "{range:?}"
    );
    let (url, _) = stand_in(NOT_FOUND, false).await;
    let store = S3Store::new(config(&url, true)).unwrap();
    assert_eq!(store.head(&key).await.unwrap_err(), StoreError::NotFound);
    assert_eq!(store.delete(&key).await, Ok(()));
}

#[tokio::test]
async fn every_call_has_a_deadline() {
    let (url, seen) = stand_in("", true).await;
    let store = S3Store::new(config(&url, true)).unwrap();
    let key = ObjectKey::probe(uuid::Uuid::now_v7());
    let started = std::time::Instant::now();
    for outcome in [
        store.head(&key).await.map(drop),
        store.get_range(&key, 8, "\"e\"").await.map(drop),
        store.delete(&key).await,
        store
            .put_immutable(&key, Bytes::from_static(b"x"), "x")
            .await,
    ] {
        assert!(
            matches!(outcome, Err(StoreError::Unavailable(_))),
            "{outcome:?}"
        );
    }
    // Four calls of a 500 ms deadline each, never the stand-in's 30 s; no retry inside a call.
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(seen.load(Ordering::Relaxed), 4);
}
