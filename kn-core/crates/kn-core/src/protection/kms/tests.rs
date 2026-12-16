#![allow(clippy::unwrap_used)]

use std::sync::atomic::AtomicBool;

use core_protection::{DekId, Owner};
use uuid::Uuid;

use super::*;

/// A wire that records every request and answers by a script.
#[derive(Default)]
struct Script {
    requests: Mutex<Vec<(String, String, Option<Value>)>>,
    status: Mutex<u16>,
    body: Mutex<Vec<u8>>,
    delay: Mutex<Duration>,
    down: AtomicBool,
    active: AtomicUsize,
    peak: AtomicUsize,
}

impl Script {
    fn answering(status: u16, body: Value) -> Arc<Self> {
        let script = Self::default();
        *script.status.lock().unwrap() = status;
        *script.body.lock().unwrap() = serde_json::to_vec(&body).unwrap();
        Arc::new(script)
    }
}

#[async_trait]
impl Wire for Script {
    async fn send(
        &self,
        method: &'static str,
        path: &str,
        body: Option<Vec<u8>>,
        _: Duration,
    ) -> Result<(u16, Vec<u8>), ProviderError> {
        let now = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(now, Ordering::SeqCst);
        self.requests.lock().unwrap().push((
            method.to_owned(),
            path.to_owned(),
            body.map(|bytes| serde_json::from_slice(&bytes).unwrap()),
        ));
        let delay = *self.delay.lock().unwrap();
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        self.active.fetch_sub(1, Ordering::SeqCst);
        if self.down.load(Ordering::SeqCst) {
            return Err(ProviderError::Unavailable);
        }
        Ok((*self.status.lock().unwrap(), self.body.lock().unwrap().clone()))
    }
}

fn context() -> WrapContext {
    WrapContext {
        owner: Owner::Tenant(Uuid::from_u128(1)),
        purpose: "field".to_owned(),
        dek: DekId(Uuid::from_u128(2)),
    }
}

fn provider(script: Arc<Script>, tuning: Tuning) -> KmsProvider {
    KmsProvider::new(script, move || tuning)
}

const D: Duration = Duration::from_secs(1);

/// R13: the four calls, their paths, members and Base64, exactly as the protocol documents.
#[tokio::test]
async fn adapter_protocol_golden_requests() {
    let key = STANDARD.encode([7_u8; 32]);
    let script = Script::answering(200, json!({"plaintext": key, "wrapped": STANDARD.encode(b"wrapped")}));
    let kms = provider(script.clone(), Tuning::default());
    let generated = kms.generate("tenant-a", &context(), D).await.unwrap();
    assert_eq!(*generated.plaintext.expose(), [7; 32]);
    assert_eq!(generated.wrapped, b"wrapped");
    let unwrapped = kms.unwrap("tenant-a", b"wrapped", &context(), D).await.unwrap();
    assert_eq!(*unwrapped.expose(), [7; 32]);
    let moved = kms.rewrap("old", "new", b"wrapped", &context(), D).await.unwrap();
    assert_eq!(moved, b"wrapped");
    *script.body.lock().unwrap() = serde_json::to_vec(&json!({"usable": false, "reason": "disabled"})).unwrap();
    let check = kms.check("key/with space", D).await.unwrap();
    assert_eq!((check.usable, check.reason.as_str()), (false, "disabled"));
    let context = json!({
        "owner": "00000000-0000-0000-0000-000000000001",
        "purpose": "field",
        "dek": "00000000-0000-0000-0000-000000000002",
    });
    let requests = script.requests.lock().unwrap().clone();
    assert_eq!(
        requests,
        vec![
            (
                "POST".to_owned(),
                "/v1/generate".to_owned(),
                Some(json!({"kekRef": "tenant-a", "context": context}))
            ),
            (
                "POST".to_owned(),
                "/v1/unwrap".to_owned(),
                Some(json!({"kekRef": "tenant-a", "wrapped": STANDARD.encode(b"wrapped"), "context": context}))
            ),
            (
                "POST".to_owned(),
                "/v1/rewrap".to_owned(),
                Some(json!({
                    "oldKekRef": "old", "newKekRef": "new",
                    "wrapped": STANDARD.encode(b"wrapped"), "context": context
                }))
            ),
            ("GET".to_owned(), "/v1/keys/key%2Fwith%20space".to_owned(), None),
        ]
    );
}

/// R13, R29: the adapter's statuses map to the closed error enum.
#[tokio::test]
async fn statuses_map_to_the_closed_error_enum() {
    for (status, expected) in [
        (403, ProviderError::Denied),
        (404, ProviderError::NotFound),
        (422, ProviderError::Invalid),
        (401, ProviderError::Unavailable),
        (429, ProviderError::Unavailable),
        (503, ProviderError::Unavailable),
    ] {
        let kms = provider(
            Script::answering(status, json!({"error": {"code": "x"}})),
            Tuning::default(),
        );
        assert_eq!(
            kms.unwrap("default", b"w", &context(), D).await.err(),
            Some(expected),
            "{status}"
        );
    }
    // A refusal on `check` is an answer, not an error.
    let kms = provider(Script::answering(403, json!({})), Tuning::default());
    assert!(!kms.check("default", D).await.unwrap().usable);
    // A 200 that is not the documented shape is `Invalid`: no key, no panic.
    let kms = provider(
        Script::answering(200, json!({"plaintext": "not base64!!"})),
        Tuning::default(),
    );
    assert_eq!(
        kms.unwrap("default", b"w", &context(), D).await.err(),
        Some(ProviderError::Invalid)
    );
    let short = Script::answering(200, json!({"plaintext": STANDARD.encode([1_u8; 16])}));
    assert_eq!(
        provider(short, Tuning::default())
            .unwrap("default", b"w", &context(), D)
            .await
            .err(),
        Some(ProviderError::Invalid)
    );
}

/// R17: a call past its deadline is `Unavailable`; at most `max_concurrent` are in flight and a
/// call past the cap waits at most the deadline for a slot.
#[tokio::test]
async fn deadline_and_concurrency_cap() {
    let script = Script::answering(200, json!({"plaintext": STANDARD.encode([1_u8; 32])}));
    *script.delay.lock().unwrap() = Duration::from_millis(80);
    let tuning = Tuning {
        timeout: Duration::from_millis(40),
        ..Tuning::default()
    };
    let slow = provider(script.clone(), tuning);
    assert_eq!(
        slow.unwrap("default", b"w", &context(), D).await.err(),
        Some(ProviderError::Unavailable)
    );

    let script = Script::answering(200, json!({"plaintext": STANDARD.encode([1_u8; 32])}));
    *script.delay.lock().unwrap() = Duration::from_millis(60);
    let tuning = Tuning {
        timeout: Duration::from_millis(400),
        max_concurrent: 2,
        breaker_failures: 1000,
        ..Tuning::default()
    };
    let kms = Arc::new(provider(script.clone(), tuning));
    let mut calls = Vec::new();
    for _ in 0..6 {
        let kms = kms.clone();
        calls.push(tokio::spawn(async move {
            kms.unwrap("default", b"w", &context(), D).await.is_ok()
        }));
    }
    for call in calls {
        assert!(call.await.unwrap());
    }
    assert!(
        script.peak.load(Ordering::SeqCst) <= 2,
        "peak {}",
        script.peak.load(Ordering::SeqCst)
    );
    // A cap of one and a slow call: the second waits past its own deadline and fails.
    let script = Script::answering(200, json!({"plaintext": STANDARD.encode([1_u8; 32])}));
    *script.delay.lock().unwrap() = Duration::from_millis(200);
    let tight = Arc::new(provider(
        script,
        Tuning {
            timeout: Duration::from_millis(60),
            max_concurrent: 1,
            breaker_failures: 1000,
            ..Tuning::default()
        },
    ));
    let first = {
        let tight = tight.clone();
        tokio::spawn(async move { tight.unwrap("default", b"w", &context(), D).await })
    };
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert_eq!(
        tight.unwrap("default", b"w", &context(), D).await.err(),
        Some(ProviderError::Unavailable)
    );
    assert_eq!(first.await.unwrap().err(), Some(ProviderError::Unavailable));
}

/// R17: the breaker opens after N consecutive unavailable results, fails at once without a
/// request while open, half-opens after the window, and a good answer closes it.
#[tokio::test]
async fn breaker_opens_and_half_opens() {
    let script = Script::answering(200, json!({"plaintext": STANDARD.encode([1_u8; 32])}));
    script.down.store(true, Ordering::SeqCst);
    let kms = provider(
        script.clone(),
        Tuning {
            breaker_failures: 3,
            breaker_open: Duration::from_millis(100),
            ..Tuning::default()
        },
    );
    for _ in 0..3 {
        assert_eq!(
            kms.unwrap("default", b"w", &context(), D).await.err(),
            Some(ProviderError::Unavailable)
        );
    }
    assert!(kms.is_open());
    let sent = script.requests.lock().unwrap().len();
    assert_eq!(sent, 3);
    // Open: fails at once, no request.
    assert_eq!(
        kms.unwrap("default", b"w", &context(), D).await.err(),
        Some(ProviderError::Unavailable)
    );
    assert_eq!(script.requests.lock().unwrap().len(), 3);
    // Half-open: the first call after the window goes through (and fails again: still down).
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert_eq!(
        kms.unwrap("default", b"w", &context(), D).await.err(),
        Some(ProviderError::Unavailable)
    );
    assert_eq!(script.requests.lock().unwrap().len(), 4);
    assert!(kms.is_open());
    // The KMS is back: the next probe closes it.
    script.down.store(false, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert!(kms.unwrap("default", b"w", &context(), D).await.is_ok());
    assert!(!kms.is_open());
    // A refusal is an answer: it never counts against the breaker.
    let denied = provider(
        Script::answering(403, json!({})),
        Tuning {
            breaker_failures: 1,
            ..Tuning::default()
        },
    );
    for _ in 0..3 {
        assert_eq!(
            denied.unwrap("default", b"w", &context(), D).await.err(),
            Some(ProviderError::Denied)
        );
    }
    assert!(!denied.is_open());
}

/// R14: `https`, or `http` to a loopback host only; no credentials in the URL.
#[test]
fn the_endpoint_is_https_or_loopback_http() {
    assert!(endpoint("https://kms.example.test").is_ok());
    assert!(endpoint("https://kms.example.test:8443/base/").is_ok());
    assert!(endpoint("http://127.0.0.1:9000").is_ok());
    assert!(endpoint("http://localhost:9000").is_ok());
    assert!(endpoint("http://[::1]:9000").is_ok());
    for bad in [
        "http://kms.example.test",
        "http://10.0.0.5",
        "ftp://kms.example.test",
        "https://user:pw@kms.example.test",
        "not a url",
    ] {
        assert!(endpoint(bad).is_err(), "{bad}");
    }
}
