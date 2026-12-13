//! The ACME client of custom hosts (kn-dev spec p9/10 R15–R17, C5, C6; RFC 8555, RFC 8737,
//! RFC 9773). Protocol only: the messages, the JWS, the `tls-alpn-01` key authorization, the CSR
//! and the leaf's facts. It holds no key store and no database: kn-core's `certificates` module
//! keeps the account key and each certificate key in the vault's platform envelope and drives an
//! order. The transport is a [`Transport`], kn-egress in a process (only the directory's origin is
//! ever reached, [`Client::check_url`]) and an in-process fake CA in tests ([`fake`]).
//!
//! Every call is bounded by the client's HTTP timeout (rule 8); the caller bounds a whole order.
//! A failure keeps only the ACME problem's `type` and `detail` ([`AcmeError::error_type`],
//! [`AcmeError::detail`]): never a key, a nonce or a JWS.

pub mod cert;
#[cfg(any(test, feature = "testing"))]
pub mod fake;
#[cfg(test)]
mod tests;

use std::time::Duration;

use futures::future::BoxFuture;
use kn_jose::{SigningKey, b64url};
use serde::Deserialize;
use serde_json::{Value, json};

/// The only challenge type Kelta answers (C6).
pub const TLS_ALPN_01: &str = "tls-alpn-01";

/// RFC 5280's `cessationOfOperation`, the reason of every revocation (R6).
pub const CESSATION_OF_OPERATION: u8 = 5;

/// The largest ACME answer read.
pub const MAX_BODY: usize = 1024 * 1024;

/// An HTTP method the client sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// The directory and renewal information.
    Get,
    /// `newNonce`.
    Head,
    /// Every JWS request.
    Post,
}

/// One request: `body` is a flattened JWS (`application/jose+json`) on a `Post`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpRequest {
    /// The method.
    pub method: Method,
    /// The absolute URL, on the directory's origin.
    pub url: String,
    /// The JWS, on a `Post`.
    pub body: Option<Vec<u8>>,
    /// The `Accept` header, when not JSON.
    pub accept: Option<&'static str>,
}

/// One answer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HttpResponse {
    /// The status.
    pub status: u16,
    /// `Location`.
    pub location: Option<String>,
    /// `Replay-Nonce`.
    pub nonce: Option<String>,
    /// `Retry-After`, in seconds.
    pub retry_after: Option<u64>,
    /// The body, at most [`MAX_BODY`].
    pub body: Vec<u8>,
}

/// Why a request got no answer.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TransportError {
    /// No answer in time.
    #[error("timed out")]
    Timeout,
    /// The connection, TLS, the egress policy or the body cap; the text names no value.
    #[error("{0}")]
    Failed(String),
}

/// How the client reaches the CA.
pub trait Transport: Send + Sync {
    /// Sends one request.
    fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, TransportError>>;
}

/// An ACME problem document (RFC 8555 §6.7), `type` and `detail` only.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Problem {
    /// The problem type URN.
    #[serde(rename = "type", default)]
    pub kind: String,
    /// The CA's text.
    #[serde(default)]
    pub detail: String,
}

/// Why an ACME step failed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AcmeError {
    /// The CA answered a problem.
    #[error("{} ({status}): {}", problem.kind, problem.detail)]
    Problem {
        /// The HTTP status.
        status: u16,
        /// The problem.
        problem: Problem,
    },
    /// A call exceeded the HTTP timeout, or the order its deadline.
    #[error("timed out")]
    Timeout,
    /// No answer.
    #[error("transport: {0}")]
    Transport(String),
    /// An answer this client cannot use.
    #[error("protocol: {0}")]
    Protocol(&'static str),
    /// A URL off the directory's origin (the client never follows one).
    #[error("a URL off the directory's origin")]
    OffOrigin,
    /// A key could not be made or used.
    #[error("key: {0}")]
    Key(&'static str),
}

impl AcmeError {
    /// `certificate.error.type`: the problem's URN, else a `urn:kn:acme:*` of the failure.
    pub fn error_type(&self) -> String {
        match self {
            Self::Problem { problem, .. } if !problem.kind.is_empty() => problem.kind.clone(),
            Self::Problem { .. } => "urn:kn:acme:problem".to_owned(),
            Self::Timeout => "urn:kn:acme:timeout".to_owned(),
            Self::Transport(_) => "urn:kn:acme:transport".to_owned(),
            Self::Protocol(_) => "urn:kn:acme:protocol".to_owned(),
            Self::OffOrigin => "urn:kn:acme:off-origin".to_owned(),
            Self::Key(_) => "urn:kn:acme:key".to_owned(),
        }
    }

    /// `certificate.error.detail`: the CA's text or ours, at most 500 characters.
    pub fn detail(&self) -> String {
        let text = match self {
            Self::Problem { problem, .. } => problem.detail.clone(),
            other => other.to_string(),
        };
        text.chars().take(500).collect()
    }

    fn from_transport(error: TransportError) -> Self {
        match error {
            TransportError::Timeout => Self::Timeout,
            TransportError::Failed(why) => Self::Transport(why),
        }
    }
}

/// The directory (RFC 8555 §7.1.1), with `renewalInfo` (RFC 9773).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Directory {
    /// `newNonce`.
    pub new_nonce: String,
    /// `newAccount`.
    pub new_account: String,
    /// `newOrder`.
    pub new_order: String,
    /// `revokeCert`.
    pub revoke_cert: String,
    /// `renewalInfo`, when the CA serves ARI.
    #[serde(default)]
    pub renewal_info: Option<String>,
}

/// An identifier.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Identifier {
    /// `dns`.
    #[serde(rename = "type")]
    pub kind: String,
    /// The host.
    pub value: String,
}

/// An order (RFC 8555 §7.1.3).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Order {
    /// `pending`, `ready`, `processing`, `valid` or `invalid`.
    pub status: String,
    /// What it is for.
    #[serde(default)]
    pub identifiers: Vec<Identifier>,
    /// Its authorizations.
    #[serde(default)]
    pub authorizations: Vec<String>,
    /// The finalize URL.
    pub finalize: String,
    /// The certificate URL, once `valid`.
    #[serde(default)]
    pub certificate: Option<String>,
    /// Why it is `invalid`.
    #[serde(default)]
    pub error: Option<Problem>,
}

/// A challenge.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Challenge {
    /// Its type.
    #[serde(rename = "type")]
    pub kind: String,
    /// Where to answer it.
    pub url: String,
    /// The token.
    #[serde(default)]
    pub token: Option<String>,
    /// Its status.
    #[serde(default)]
    pub status: String,
    /// Why it failed.
    #[serde(default)]
    pub error: Option<Problem>,
}

/// An authorization (RFC 8555 §7.1.4).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Authorization {
    /// `pending`, `valid`, `invalid`, `deactivated`, `expired` or `revoked`.
    pub status: String,
    /// What it is for.
    pub identifier: Identifier,
    /// Its challenges.
    #[serde(default)]
    pub challenges: Vec<Challenge>,
}

impl Authorization {
    /// The `tls-alpn-01` challenge: the only one Kelta answers (C6).
    pub fn tls_alpn(&self) -> Option<&Challenge> {
        self.challenges.iter().find(|c| c.kind == TLS_ALPN_01)
    }

    /// The first challenge's error, for a failed authorization.
    pub fn problem(&self) -> Option<Problem> {
        self.challenges.iter().find_map(|c| c.error.clone())
    }
}

/// An ARI window (RFC 9773 §4.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenewalWindow {
    /// When renewal should start.
    pub start: jiff::Timestamp,
    /// When it should be done.
    pub end: jiff::Timestamp,
}

/// RFC 8555 §8.1: `token.thumbprint(account key)`.
pub fn key_authorization(token: &str, account: &SigningKey) -> String {
    format!("{token}.{}", account.public_key().thumbprint())
}

/// R17's answer: base64url (no padding) of the SHA-256 of the key authorization, the value of
/// RFC 8737 §3's `acmeIdentifier` extension.
pub fn tls_alpn_digest(key_authorization: &str) -> String {
    kn_jose::sha256_b64url(key_authorization.as_bytes())
}

/// The JWK of the account key, as RFC 7638 orders it.
pub fn account_jwk(key: &SigningKey) -> Value {
    let public = key.public_key();
    json!({ "crv": "P-256", "kty": "EC", "x": public.x(), "y": public.y() })
}

/// `scheme://host[:port]` of an absolute `https` URL.
fn origin_of(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    Some(format!("https://{}", authority.to_ascii_lowercase()))
}

/// An ACME client bound to one directory and one account key.
pub struct Client<'a> {
    transport: &'a dyn Transport,
    directory: Directory,
    origin: String,
    key: &'a SigningKey,
    account: Option<String>,
    nonce: Option<String>,
    http_timeout: Duration,
}

impl std::fmt::Debug for Client<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("origin", &self.origin)
            .finish_non_exhaustive()
    }
}

impl<'a> Client<'a> {
    /// Reads the directory at `directory_url` (an `https` URL) and binds the client to its
    /// origin: every URL the CA names must be on it.
    pub async fn connect(
        transport: &'a dyn Transport,
        directory_url: &str,
        key: &'a SigningKey,
        http_timeout: Duration,
    ) -> Result<Self, AcmeError> {
        let origin = origin_of(directory_url).ok_or(AcmeError::OffOrigin)?;
        let mut client = Self {
            transport,
            directory: Directory {
                new_nonce: String::new(),
                new_account: String::new(),
                new_order: String::new(),
                revoke_cert: String::new(),
                renewal_info: None,
            },
            origin,
            key,
            account: None,
            nonce: None,
            http_timeout,
        };
        let answer = client.call(Method::Get, directory_url, None, None).await?;
        if answer.status != 200 {
            return Err(problem_of(&answer));
        }
        let directory: Directory =
            serde_json::from_slice(&answer.body).map_err(|_| AcmeError::Protocol("the directory does not parse"))?;
        for url in [
            &directory.new_nonce,
            &directory.new_account,
            &directory.new_order,
            &directory.revoke_cert,
        ] {
            client.check_url(url)?;
        }
        if let Some(url) = &directory.renewal_info {
            client.check_url(url)?;
        }
        client.directory = directory;
        Ok(client)
    }

    /// The directory.
    pub fn directory(&self) -> &Directory {
        &self.directory
    }

    /// The account URL, once known.
    pub fn account(&self) -> Option<&str> {
        self.account.as_deref()
    }

    /// Uses a stored account URL.
    pub fn with_account(mut self, url: String) -> Result<Self, AcmeError> {
        self.check_url(&url)?;
        self.account = Some(url);
        Ok(self)
    }

    /// Refuses a URL off the directory's origin (R15: the client reaches only that host).
    pub fn check_url(&self, url: &str) -> Result<(), AcmeError> {
        match origin_of(url) {
            Some(origin) if origin == self.origin => Ok(()),
            _ => Err(AcmeError::OffOrigin),
        }
    }

    async fn call(
        &self,
        method: Method,
        url: &str,
        body: Option<Vec<u8>>,
        accept: Option<&'static str>,
    ) -> Result<HttpResponse, AcmeError> {
        self.check_url(url)?;
        let request = HttpRequest {
            method,
            url: url.to_owned(),
            body,
            accept,
        };
        match tokio::time::timeout(self.http_timeout, self.transport.send(request)).await {
            Ok(Ok(answer)) => Ok(answer),
            Ok(Err(error)) => Err(AcmeError::from_transport(error)),
            Err(_) => Err(AcmeError::Timeout),
        }
    }

    async fn fresh_nonce(&mut self) -> Result<String, AcmeError> {
        if let Some(nonce) = self.nonce.take() {
            return Ok(nonce);
        }
        let url = self.directory.new_nonce.clone();
        let answer = self.call(Method::Head, &url, None, None).await?;
        answer.nonce.ok_or(AcmeError::Protocol("newNonce answered no nonce"))
    }

    fn jws(&self, url: &str, nonce: &str, payload: Option<&Value>, use_jwk: bool) -> Result<Vec<u8>, AcmeError> {
        let mut protected = json!({ "alg": "ES256", "nonce": nonce, "url": url });
        if use_jwk {
            protected["jwk"] = account_jwk(self.key);
        } else {
            let kid = self.account.as_deref().ok_or(AcmeError::Protocol("no account"))?;
            protected["kid"] = Value::String(kid.to_owned());
        }
        let protected = b64url(serde_json::to_vec(&protected).map_err(|_| AcmeError::Protocol("header"))?);
        let payload = match payload {
            Some(value) => b64url(serde_json::to_vec(value).map_err(|_| AcmeError::Protocol("payload"))?),
            None => String::new(),
        };
        let signature = self
            .key
            .sign_bytes(format!("{protected}.{payload}").as_bytes())
            .map_err(|_| AcmeError::Key("the account key does not sign"))?;
        let body = json!({ "protected": protected, "payload": payload, "signature": b64url(signature) });
        serde_json::to_vec(&body).map_err(|_| AcmeError::Protocol("body"))
    }

    /// One signed POST (or POST-as-GET with `payload` `None`); a `badNonce` is retried once.
    async fn post(
        &mut self,
        url: &str,
        payload: Option<&Value>,
        use_jwk: bool,
        accept: Option<&'static str>,
    ) -> Result<HttpResponse, AcmeError> {
        let mut retried = false;
        loop {
            let nonce = self.fresh_nonce().await?;
            let body = self.jws(url, &nonce, payload, use_jwk)?;
            let answer = self.call(Method::Post, url, Some(body), accept).await?;
            self.nonce = answer.nonce.clone();
            if (200..300).contains(&answer.status) {
                return Ok(answer);
            }
            let error = problem_of(&answer);
            let bad_nonce = matches!(&error, AcmeError::Problem { problem, .. }
                if problem.kind == "urn:ietf:params:acme:error:badNonce");
            if bad_nonce && !retried {
                retried = true;
                continue;
            }
            return Err(error);
        }
    }

    /// Creates (or finds) the account of the key (RFC 8555 §7.3): the CA's terms agreed, the
    /// contacts given. Answers its URL and keeps it.
    pub async fn new_account(&mut self, contact: &[String], terms_agreed: bool) -> Result<String, AcmeError> {
        let url = self.directory.new_account.clone();
        let payload = json!({ "termsOfServiceAgreed": terms_agreed, "contact": contact });
        let answer = self.post(&url, Some(&payload), true, None).await?;
        let account = answer
            .location
            .ok_or(AcmeError::Protocol("newAccount answered no Location"))?;
        self.check_url(&account)?;
        self.account = Some(account.clone());
        Ok(account)
    }

    /// Orders a certificate for exactly `host` (R15). Answers the order's URL and the order.
    pub async fn new_order(&mut self, host: &str) -> Result<(String, Order), AcmeError> {
        let url = self.directory.new_order.clone();
        let payload = json!({ "identifiers": [{ "type": "dns", "value": host }] });
        let answer = self.post(&url, Some(&payload), false, None).await?;
        let location = answer
            .location
            .clone()
            .ok_or(AcmeError::Protocol("newOrder answered no Location"))?;
        self.check_url(&location)?;
        let order = parse_order(&answer)?;
        if order.identifiers.len() != 1 || order.identifiers[0].value != host || order.authorizations.len() > 1 {
            return Err(AcmeError::Protocol("the order is not for exactly the host"));
        }
        Ok((location, order))
    }

    /// The order at `url`.
    pub async fn order(&mut self, url: &str) -> Result<Order, AcmeError> {
        let answer = self.post(url, None, false, None).await?;
        parse_order(&answer)
    }

    /// The authorization at `url`.
    pub async fn authorization(&mut self, url: &str) -> Result<Authorization, AcmeError> {
        let answer = self.post(url, None, false, None).await?;
        serde_json::from_slice(&answer.body).map_err(|_| AcmeError::Protocol("the authorization does not parse"))
    }

    /// Tells the CA the challenge at `url` is ready (R17: only after core serves its digest).
    pub async fn respond(&mut self, url: &str) -> Result<(), AcmeError> {
        self.post(url, Some(&json!({})), false, None).await.map(|_| ())
    }

    /// Finalizes with a DER CSR.
    pub async fn finalize(&mut self, url: &str, csr_der: &[u8]) -> Result<Order, AcmeError> {
        let answer = self
            .post(url, Some(&json!({ "csr": b64url(csr_der) })), false, None)
            .await?;
        parse_order(&answer)
    }

    /// The certificate chain at `url`, as PEM.
    pub async fn certificate(&mut self, url: &str) -> Result<String, AcmeError> {
        let answer = self
            .post(url, None, false, Some("application/pem-certificate-chain"))
            .await?;
        String::from_utf8(answer.body).map_err(|_| AcmeError::Protocol("the chain is not text"))
    }

    /// The CA's renewal window for the certificate whose ARI id is `cert_id` (RFC 9773), when it
    /// serves ARI; `None` otherwise.
    pub async fn renewal_info(&self, cert_id: &str) -> Result<Option<RenewalWindow>, AcmeError> {
        let Some(base) = &self.directory.renewal_info else {
            return Ok(None);
        };
        let url = format!("{}/{cert_id}", base.trim_end_matches('/'));
        let answer = self.call(Method::Get, &url, None, None).await?;
        if answer.status == 404 {
            return Ok(None);
        }
        if answer.status != 200 {
            return Err(problem_of(&answer));
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Window {
            start: String,
            end: String,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Info {
            suggested_window: Window,
        }
        let info: Info = serde_json::from_slice(&answer.body).map_err(|_| AcmeError::Protocol("ARI does not parse"))?;
        let start = info
            .suggested_window
            .start
            .parse()
            .map_err(|_| AcmeError::Protocol("ARI start"))?;
        let end = info
            .suggested_window
            .end
            .parse()
            .map_err(|_| AcmeError::Protocol("ARI end"))?;
        Ok(Some(RenewalWindow { start, end }))
    }

    /// Revokes a certificate (DER) with `reason` (R6: [`CESSATION_OF_OPERATION`]).
    pub async fn revoke(&mut self, certificate_der: &[u8], reason: u8) -> Result<(), AcmeError> {
        let url = self.directory.revoke_cert.clone();
        let payload = json!({ "certificate": b64url(certificate_der), "reason": reason });
        match self.post(&url, Some(&payload), false, None).await {
            Ok(_) => Ok(()),
            // Revoked already: the job's goal holds.
            Err(AcmeError::Problem { problem, .. }) if problem.kind == "urn:ietf:params:acme:error:alreadyRevoked" => {
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    /// Polls the authorization until it leaves `pending` (or `processing`), by `deadline`.
    pub async fn settle_authorization(
        &mut self,
        url: &str,
        deadline: tokio::time::Instant,
    ) -> Result<Authorization, AcmeError> {
        loop {
            let authz = self.authorization(url).await?;
            if authz.status != "pending" && authz.status != "processing" {
                return Ok(authz);
            }
            pause(deadline).await?;
        }
    }

    /// Polls the order until it leaves `pending`, `ready` (unless `ready` is what is awaited)
    /// and `processing`, by `deadline`.
    pub async fn settle_order(
        &mut self,
        url: &str,
        until_ready: bool,
        deadline: tokio::time::Instant,
    ) -> Result<Order, AcmeError> {
        loop {
            let order = self.order(url).await?;
            let waiting = match order.status.as_str() {
                "pending" | "processing" => true,
                "ready" => !until_ready,
                _ => false,
            };
            if !waiting {
                return Ok(order);
            }
            pause(deadline).await?;
        }
    }

    /// Deactivates an authorization (R15: a release ends the open order, best effort).
    pub async fn deactivate(&mut self, url: &str) -> Result<(), AcmeError> {
        self.post(url, Some(&json!({ "status": "deactivated" })), false, None)
            .await
            .map(|_| ())
    }
}

/// One polling pause (a second), or [`AcmeError::Timeout`] past the order's deadline.
async fn pause(deadline: tokio::time::Instant) -> Result<(), AcmeError> {
    let next = tokio::time::Instant::now() + Duration::from_secs(1);
    if next >= deadline {
        return Err(AcmeError::Timeout);
    }
    tokio::time::sleep_until(next).await;
    Ok(())
}

fn parse_order(answer: &HttpResponse) -> Result<Order, AcmeError> {
    serde_json::from_slice(&answer.body).map_err(|_| AcmeError::Protocol("the order does not parse"))
}

fn problem_of(answer: &HttpResponse) -> AcmeError {
    let problem = serde_json::from_slice::<Problem>(&answer.body).unwrap_or_default();
    AcmeError::Problem {
        status: answer.status,
        problem,
    }
}
