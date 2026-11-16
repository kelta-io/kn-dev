//! The `smtp-login` test's codes against a local relay (kn-dev spec p3/05 C17).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use crate::test_smtp::{Accept, CA, Mode, Relay};

fn request(host: &str, password: &str, timeout_ms: u64) -> Request {
    let body = serde_json::json!({
        "credentialType": "smtp-login",
        "properties": {"host": host, "username": "kelta"},
        "secret": {"password": password},
        "timeoutMs": timeout_ms,
    });
    parse(body.to_string().as_bytes()).unwrap_or_else(|_| panic!("valid request"))
}

#[tokio::test]
async fn smtp_login_test_codes() {
    let trusted = Roots::with_extra_pem(CA).unwrap();
    let starttls = Relay::start(
        Mode::Plain { starttls: true },
        "PLAIN LOGIN",
        Accept::Password("pw-1"),
    )
    .await;
    let implicit = Relay::start(Mode::Implicit, "LOGIN", Accept::Password("pw-1")).await;

    // PASSED over required STARTTLS and over implicit TLS: EHLO, AUTH, QUIT.
    let (code, _) = run(
        &request("localhost", "pw-1", 5000),
        starttls.port,
        Tls::StartTls,
        &trusted,
    )
    .await;
    assert_eq!(code, Code::Ok);
    assert_eq!(answer(code, Duration::from_millis(7))["status"], "PASSED");
    let (code, _) = run(
        &request("localhost", "pw-1", 5000),
        implicit.port,
        Tls::Tls,
        &trusted,
    )
    .await;
    assert_eq!(code, Code::Ok);
    let sessions = starttls.sessions(1).await;
    assert!(sessions[0].encrypted && sessions[0].quit && !sessions[0].delivered);
    assert_eq!(
        sessions[0].login,
        Some(("kelta".to_owned(), "pw-1".to_owned()))
    );

    // REJECTED on the relay's 535.
    let (code, _) = run(
        &request("localhost", "wrong", 5000),
        starttls.port,
        Tls::StartTls,
        &trusted,
    )
    .await;
    assert_eq!(code, Code::Rejected);
    let failed = answer(code, Duration::from_millis(3));
    assert_eq!(failed["status"], "FAILED");
    assert_eq!(failed["code"], "REJECTED");
    assert!(!failed.to_string().contains("SECRET-REPLY"));

    // TLS_REQUIRED without connecting.
    let before = starttls.settled().await.len();
    let (code, duration) = run(
        &request("localhost", "pw-1", 5000),
        starttls.port,
        Tls::None,
        &trusted,
    )
    .await;
    assert_eq!((code, duration), (Code::TlsRequired, Duration::ZERO));
    assert_eq!(starttls.settled().await.len(), before);

    // TLS_FAILED: an untrusted certificate, another name, or no STARTTLS offered.
    let (code, _) = run(
        &request("localhost", "pw-1", 5000),
        starttls.port,
        Tls::StartTls,
        &Roots::webpki(),
    )
    .await;
    assert_eq!(code, Code::TlsFailed);
    let (code, _) = run(
        &request("127.0.0.1", "pw-1", 5000),
        implicit.port,
        Tls::Tls,
        &trusted,
    )
    .await;
    assert_eq!(code, Code::TlsFailed);
    let plain = Relay::start(Mode::Plain { starttls: false }, "PLAIN LOGIN", Accept::Any).await;
    let (code, _) = run(
        &request("localhost", "pw-1", 5000),
        plain.port,
        Tls::StartTls,
        &trusted,
    )
    .await;
    assert_eq!(code, Code::TlsFailed);
    assert!(
        plain
            .sessions(1)
            .await
            .iter()
            .all(|session| !session.auth_attempted)
    );

    // TIMEOUT: a relay that never greets, bounded by timeoutMs.
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = silent.local_addr().unwrap().port();
    let hold = tokio::spawn(async move {
        let (socket, _) = silent.accept().await.unwrap();
        tokio::time::sleep(Duration::from_secs(10)).await;
        drop(socket);
    });
    let (code, duration) = run(
        &request("localhost", "pw-1", 1000),
        port,
        Tls::StartTls,
        &trusted,
    )
    .await;
    assert_eq!(code, Code::Timeout);
    assert!(duration < Duration::from_secs(3));
    hold.abort();

    // UNREACHABLE: nothing listens.
    let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = closed.local_addr().unwrap().port();
    drop(closed);
    let (code, _) = run(
        &request("localhost", "pw-1", 2000),
        port,
        Tls::StartTls,
        &trusted,
    )
    .await;
    assert_eq!(code, Code::Unreachable);
}

#[test]
fn a_request_outside_the_contract_is_refused_without_its_values() {
    for body in [
        serde_json::json!({}),
        serde_json::json!({"credentialType": "github-token", "properties": {"host": "localhost", "username": "kelta"}, "secret": {"password": "SECRET"}, "timeoutMs": 1000}),
        serde_json::json!({"credentialType": "smtp-login", "properties": {"host": "localhost", "username": "kelta"}, "secret": {"password": "SECRET"}, "timeoutMs": 30001}),
        serde_json::json!({"credentialType": "smtp-login", "properties": {"host": "localhost", "username": "kelta", "port": 25}, "secret": {"password": "SECRET"}, "timeoutMs": 1000}),
        serde_json::json!({"credentialType": "smtp-login", "properties": {"host": "localhost", "username": "kelta"}, "secret": {"password": ""}, "timeoutMs": 1000}),
        serde_json::json!({"credentialType": "smtp-login", "properties": {"host": "localhost", "username": "kelta"}, "secret": {"password": 7}, "timeoutMs": 1000}),
    ] {
        let reason = parse(body.to_string().as_bytes()).err().unwrap();
        assert!(!reason.contains("SECRET") && !reason.contains("kelta"));
    }
}
