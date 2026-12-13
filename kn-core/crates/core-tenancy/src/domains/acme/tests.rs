use std::time::Duration;

use kn_jose::SigningKey;

use super::fake::{DIRECTORY, FakeCa, Fault, Step};
use super::*;

const TIMEOUT: Duration = Duration::from_secs(5);

async fn issue(ca: &FakeCa, account: &SigningKey, host: &str) -> Result<(String, String), AcmeError> {
    let mut client = Client::connect(ca, DIRECTORY, account, TIMEOUT).await?;
    client.new_account(&[], true).await?;
    let (order_url, order) = client.new_order(host).await?;
    let authz = client.authorization(&order.authorizations[0]).await?;
    let challenge = authz.tls_alpn().ok_or(AcmeError::Protocol("no tls-alpn-01"))?.clone();
    let digest = tls_alpn_digest(&key_authorization(challenge.token.as_deref().unwrap_or(""), account));
    client.respond(&challenge.url).await?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let authz = client.settle_authorization(&order.authorizations[0], deadline).await?;
    if authz.status != "valid" {
        return Err(AcmeError::Problem {
            status: 400,
            problem: authz.problem().unwrap_or_default(),
        });
    }
    client.settle_order(&order_url, true, deadline).await?;
    let pkcs8 = cert::new_key()?;
    let order = client.finalize(&order.finalize, &cert::csr(host, &pkcs8)?).await?;
    let chain = client.certificate(order.certificate.as_deref().unwrap_or("")).await?;
    Ok((chain, digest))
}

#[tokio::test]
async fn orders_use_tls_alpn_01() {
    let ca = FakeCa::new(true);
    let (account, _) = SigningKey::generate().unwrap();
    let (chain, digest) = issue(&ca, &account, "shop.example.org").await.unwrap();
    let seen = ca.seen();
    // Exactly the host, one order, and only tls-alpn-01 answered (C6, R15).
    assert_eq!(seen.orders, vec![vec!["shop.example.org".to_owned()]]);
    assert_eq!(seen.responded, vec!["tls-alpn-01".to_owned()]);
    assert_eq!(digest.len(), 43, "base64url SHA-256, no padding");
    let leaf = cert::leaf(&chain).unwrap();
    assert_eq!(leaf.names, vec!["shop.example.org".to_owned()]);
    assert!(leaf.ari_id.is_some(), "a leaf with an AKI has an ARI id");
    assert!(leaf.not_after > jiff::Timestamp::now());
}

#[tokio::test]
async fn one_account_per_key() {
    let ca = FakeCa::new(true);
    let (account, _) = SigningKey::generate().unwrap();
    for _ in 0..2 {
        let mut client = Client::connect(&ca, DIRECTORY, &account, TIMEOUT).await.unwrap();
        client.new_account(&[], true).await.unwrap();
    }
    assert_eq!(ca.seen().accounts_created, 1);
}

#[tokio::test]
async fn an_off_origin_url_is_refused() {
    let ca = FakeCa::new(true);
    let (account, _) = SigningKey::generate().unwrap();
    let client = Client::connect(&ca, DIRECTORY, &account, TIMEOUT).await.unwrap();
    assert_eq!(client.check_url("https://other.test/x"), Err(AcmeError::OffOrigin));
    assert_eq!(client.check_url("http://ca.test/x"), Err(AcmeError::OffOrigin));
    assert_eq!(client.check_url("https://user@ca.test/x"), Err(AcmeError::OffOrigin));
    assert!(client.check_url("https://ca.test/order/1").is_ok());
}

#[tokio::test(start_paused = true)]
async fn a_hanging_call_times_out() {
    let ca = FakeCa::new(true);
    ca.fault(Step::Directory, Fault::Hang);
    let (account, _) = SigningKey::generate().unwrap();
    let error = Client::connect(&ca, DIRECTORY, &account, TIMEOUT).await.unwrap_err();
    assert_eq!(error, AcmeError::Timeout);
    assert_eq!(error.error_type(), "urn:kn:acme:timeout");
}

#[tokio::test]
async fn a_failed_challenge_names_the_problem() {
    let ca = FakeCa::new(true);
    ca.fault(Step::Challenge, Fault::InvalidChallenge);
    let (account, _) = SigningKey::generate().unwrap();
    let error = issue(&ca, &account, "shop.example.org").await.unwrap_err();
    assert_eq!(error.error_type(), "urn:ietf:params:acme:error:incorrectResponse");
}

#[tokio::test]
async fn a_bad_nonce_is_retried_once() {
    let ca = FakeCa::new(true);
    ca.fault(Step::NewOrder, Fault::Problem("badNonce".to_owned()));
    let (account, _) = SigningKey::generate().unwrap();
    issue(&ca, &account, "shop.example.org").await.unwrap();
}

#[tokio::test]
async fn renewal_info_and_revocation() {
    let ca = FakeCa::new(true);
    let start = jiff::Timestamp::now();
    let end = start + jiff::SignedDuration::from_hours(24);
    ca.set_ari(start, end);
    let (account, _) = SigningKey::generate().unwrap();
    let (chain, _) = issue(&ca, &account, "shop.example.org").await.unwrap();
    let leaf = cert::leaf(&chain).unwrap();
    let mut client = Client::connect(&ca, DIRECTORY, &account, TIMEOUT)
        .await
        .unwrap()
        .with_account(ca_account(&ca, &account).await)
        .unwrap();
    let window = client
        .renewal_info(leaf.ari_id.as_deref().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(window.start.as_second(), start.as_second());
    client.revoke(&leaf.der, CESSATION_OF_OPERATION).await.unwrap();
    assert_eq!(ca.seen().revoked, vec![(leaf.der.clone(), CESSATION_OF_OPERATION)]);
}

async fn ca_account(ca: &FakeCa, key: &SigningKey) -> String {
    let mut client = Client::connect(ca, DIRECTORY, key, TIMEOUT).await.unwrap();
    client.new_account(&[], true).await.unwrap()
}

#[test]
fn the_key_pem_is_pkcs8() {
    let pkcs8 = cert::new_key().unwrap();
    assert!(
        cert::key_pem(&pkcs8)
            .unwrap()
            .expose()
            .starts_with("-----BEGIN PRIVATE KEY-----")
    );
}
