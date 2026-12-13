//! An in-process ACME CA for tests (feature `testing`): RFC 8555's flow over [`Transport`], with
//! JWS signatures checked, every challenge type offered (the client must pick `tls-alpn-01`), a
//! real CA key that signs each CSR, ARI, revocation, and scripted faults. It never opens a
//! socket.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::future::BoxFuture;
use kn_jose::jwk::PublicKey;
use serde_json::{Value, json};

use super::{HttpRequest, HttpResponse, Method, Transport, TransportError};

/// The fake's origin.
pub const ORIGIN: &str = "https://ca.test";
/// Its directory URL.
pub const DIRECTORY: &str = "https://ca.test/directory";

/// A scripted fault, taken once by the first request to the step it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The step answers this problem type with status 400 (or 403 for `unauthorized`).
    Problem(String),
    /// The step never answers within the client's timeout.
    Hang,
    /// The authorization fails validation (the challenge ends `invalid`).
    InvalidChallenge,
}

/// Which step a fault applies to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Step {
    /// The directory read.
    Directory,
    /// `newAccount`.
    NewAccount,
    /// `newOrder`.
    NewOrder,
    /// The challenge response.
    Challenge,
    /// `finalize`.
    Finalize,
    /// `revokeCert`.
    Revoke,
}

/// What the fake saw.
#[derive(Clone, Debug, Default)]
pub struct Seen {
    /// Accounts created (a `newAccount` that found an existing key is not counted).
    pub accounts_created: usize,
    /// Every order's identifiers.
    pub orders: Vec<Vec<String>>,
    /// The challenge types responded to.
    pub responded: Vec<String>,
    /// The revoked leaves (DER) and their reasons.
    pub revoked: Vec<(Vec<u8>, u8)>,
    /// Deactivated authorizations.
    pub deactivated: Vec<String>,
    /// Every URL requested, in order.
    pub urls: Vec<String>,
}

struct Authz {
    host: String,
    token: String,
    status: String,
    error: Option<Value>,
}

struct Order {
    host: String,
    status: String,
    authz: String,
    certificate: Option<String>,
}

struct State {
    nonces: u64,
    live_nonces: Vec<String>,
    accounts: BTreeMap<String, PublicKey>,
    next: u64,
    orders: BTreeMap<String, Order>,
    authzs: BTreeMap<String, Authz>,
    certs: BTreeMap<String, String>,
    faults: BTreeMap<Step, VecDeque<Fault>>,
    ari: Option<(jiff::Timestamp, jiff::Timestamp)>,
    validity: Duration,
    seen: Seen,
}

/// The fake CA.
#[derive(Clone)]
pub struct FakeCa {
    state: Arc<Mutex<State>>,
    issuer: Arc<rcgen::Issuer<'static, rcgen::KeyPair>>,
    issuer_pem: String,
    ari: bool,
    hang: Duration,
}

impl std::fmt::Debug for FakeCa {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeCa").finish_non_exhaustive()
    }
}

impl Default for FakeCa {
    fn default() -> Self {
        Self::new(true)
    }
}

impl FakeCa {
    /// A CA, serving ARI or not. Leaves are valid for 90 days unless [`FakeCa::set_validity`].
    pub fn new(ari: bool) -> Self {
        let key = rcgen::KeyPair::generate().unwrap_or_else(|e| panic!("a CA key: {e}"));
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap_or_else(|e| panic!("params: {e}"));
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "kn fake ACME CA");
        let cert = params
            .self_signed(&key)
            .unwrap_or_else(|e| panic!("the CA certificate: {e}"));
        let issuer_pem = cert.pem();
        let issuer = rcgen::Issuer::new(params, key);
        Self {
            state: Arc::new(Mutex::new(State {
                nonces: 0,
                live_nonces: Vec::new(),
                accounts: BTreeMap::new(),
                next: 0,
                orders: BTreeMap::new(),
                authzs: BTreeMap::new(),
                certs: BTreeMap::new(),
                faults: BTreeMap::new(),
                ari: None,
                validity: Duration::from_secs(90 * 86_400),
                seen: Seen::default(),
            })),
            issuer: Arc::new(issuer),
            issuer_pem,
            ari,
            hang: Duration::from_secs(3600),
        }
    }

    /// The CA certificate, PEM.
    pub fn root_pem(&self) -> &str {
        &self.issuer_pem
    }

    /// Queues a fault for `step`.
    pub fn fault(&self, step: Step, fault: Fault) {
        self.lock().faults.entry(step).or_default().push_back(fault);
    }

    /// The ARI window every renewal-info request answers.
    pub fn set_ari(&self, start: jiff::Timestamp, end: jiff::Timestamp) {
        self.lock().ari = Some((start, end));
    }

    /// How long issued leaves are valid.
    pub fn set_validity(&self, validity: Duration) {
        self.lock().validity = validity;
    }

    /// What the fake saw so far.
    pub fn seen(&self) -> Seen {
        self.lock().seen.clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn url(state: &mut State, kind: &str) -> String {
        state.next += 1;
        format!("{ORIGIN}/{kind}/{}", state.next)
    }

    fn nonce(state: &mut State) -> String {
        state.nonces += 1;
        let nonce = format!("nonce-{}", state.nonces);
        state.live_nonces.push(nonce.clone());
        nonce
    }

    fn answer(state: &mut State, status: u16, body: Value) -> HttpResponse {
        HttpResponse {
            status,
            location: None,
            nonce: Some(Self::nonce(state)),
            retry_after: None,
            body: serde_json::to_vec(&body).unwrap_or_default(),
        }
    }

    fn problem(state: &mut State, status: u16, kind: &str, detail: &str) -> HttpResponse {
        Self::answer(
            state,
            status,
            json!({ "type": format!("urn:ietf:params:acme:error:{kind}"), "detail": detail }),
        )
    }

    /// Checks a flattened JWS: the nonce, the url, the signature. Answers the payload (or
    /// `Null` for POST-as-GET) and the account URL (or the new JWK's key).
    fn verify(state: &mut State, url: &str, body: &[u8]) -> Result<(Value, Option<String>, PublicKey), String> {
        let jws: Value = serde_json::from_slice(body).map_err(|_| "not JSON")?;
        let field = |name: &str| jws.get(name).and_then(Value::as_str).map(str::to_owned);
        let (protected_b64, payload_b64, sig_b64) = (
            field("protected").ok_or("protected")?,
            field("payload").ok_or("payload")?,
            field("signature").ok_or("signature")?,
        );
        let decode = |s: &str| {
            use base64::Engine as _;
            base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(s)
        };
        let protected: Value =
            serde_json::from_slice(&decode(&protected_b64).map_err(|_| "b64")?).map_err(|_| "header")?;
        if protected.get("alg").and_then(Value::as_str) != Some("ES256") {
            return Err("alg".into());
        }
        if protected.get("url").and_then(Value::as_str) != Some(url) {
            return Err("url".into());
        }
        let nonce = protected.get("nonce").and_then(Value::as_str).ok_or("nonce")?;
        let Some(at) = state.live_nonces.iter().position(|n| n == nonce) else {
            return Err("badNonce".into());
        };
        state.live_nonces.remove(at);
        let (key, account) = match (protected.get("jwk"), protected.get("kid").and_then(Value::as_str)) {
            (Some(jwk), None) => {
                let mut jwk = jwk.clone();
                jwk["kid"] = json!("new");
                (PublicKey::from_jwk(&jwk).ok_or("jwk")?, None)
            }
            (None, Some(kid)) => (state.accounts.get(kid).cloned().ok_or("account")?, Some(kid.to_owned())),
            _ => return Err("jwk or kid".into()),
        };
        let signature = decode(&sig_b64).map_err(|_| "b64")?;
        if !key.verify(format!("{protected_b64}.{payload_b64}").as_bytes(), &signature) {
            return Err("signature".into());
        }
        let payload = if payload_b64.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&decode(&payload_b64).map_err(|_| "b64")?).map_err(|_| "payload")?
        };
        Ok((payload, account, key))
    }

    fn take_fault(state: &mut State, step: Step) -> Option<Fault> {
        state.faults.get_mut(&step).and_then(VecDeque::pop_front)
    }

    fn order_json(order: &Order, finalize: &str) -> Value {
        let mut body = json!({
            "status": order.status,
            "identifiers": [{ "type": "dns", "value": order.host }],
            "authorizations": [order.authz],
            "finalize": finalize,
        });
        if let Some(cert) = &order.certificate {
            body["certificate"] = json!(cert);
        }
        body
    }

    fn handle(&self, request: HttpRequest) -> Result<HttpResponse, Option<Fault>> {
        let mut state = self.lock();
        state.seen.urls.push(request.url.clone());
        let url = request.url.as_str();
        let path = url.strip_prefix(ORIGIN).ok_or(None)?;
        if request.method == Method::Get && path == "/directory" {
            if let Some(fault) = Self::take_fault(&mut state, Step::Directory) {
                return Err(Some(fault));
            }
            let mut directory = json!({
                "newNonce": format!("{ORIGIN}/new-nonce"),
                "newAccount": format!("{ORIGIN}/new-account"),
                "newOrder": format!("{ORIGIN}/new-order"),
                "revokeCert": format!("{ORIGIN}/revoke"),
            });
            if self.ari {
                directory["renewalInfo"] = json!(format!("{ORIGIN}/renewal-info"));
            }
            return Ok(Self::answer(&mut state, 200, directory));
        }
        if request.method == Method::Head && path == "/new-nonce" {
            let nonce = Self::nonce(&mut state);
            return Ok(HttpResponse {
                status: 200,
                nonce: Some(nonce),
                ..HttpResponse::default()
            });
        }
        if request.method == Method::Get && path.starts_with("/renewal-info/") {
            let Some((start, end)) = state.ari else {
                return Ok(Self::problem(&mut state, 404, "malformed", "no window"));
            };
            return Ok(Self::answer(
                &mut state,
                200,
                json!({ "suggestedWindow": { "start": start.to_string(), "end": end.to_string() } }),
            ));
        }
        if request.method != Method::Post {
            return Ok(Self::problem(&mut state, 405, "malformed", "method"));
        }
        let body = request.body.clone().unwrap_or_default();
        let (payload, account, key) = match Self::verify(&mut state, url, &body) {
            Ok(verified) => verified,
            Err(why) if why == "badNonce" => return Ok(Self::problem(&mut state, 400, "badNonce", "stale nonce")),
            Err(why) => return Ok(Self::problem(&mut state, 400, "malformed", &why)),
        };
        let step = match path {
            "/new-account" => Some(Step::NewAccount),
            "/new-order" => Some(Step::NewOrder),
            "/revoke" => Some(Step::Revoke),
            p if p.starts_with("/chall/") => Some(Step::Challenge),
            p if p.starts_with("/finalize/") => Some(Step::Finalize),
            _ => None,
        };
        let mut invalid_challenge = false;
        if let Some(step) = step {
            match Self::take_fault(&mut state, step) {
                Some(Fault::Problem(kind)) => {
                    let status = if kind == "unauthorized" { 403 } else { 400 };
                    return Ok(Self::problem(&mut state, status, &kind, "scripted"));
                }
                Some(Fault::InvalidChallenge) => invalid_challenge = true,
                Some(Fault::Hang) => return Err(Some(Fault::Hang)),
                None => {}
            }
        }
        match path {
            "/new-account" => {
                if let Some((url, _)) = state.accounts.iter().find(|(_, k)| k.thumbprint() == key.thumbprint()) {
                    let url = url.clone();
                    let mut answer = Self::answer(&mut state, 200, json!({ "status": "valid" }));
                    answer.location = Some(url);
                    return Ok(answer);
                }
                if payload.get("termsOfServiceAgreed") != Some(&json!(true)) {
                    return Ok(Self::problem(&mut state, 403, "userActionRequired", "terms"));
                }
                let url = Self::url(&mut state, "acct");
                state.accounts.insert(url.clone(), key);
                state.seen.accounts_created += 1;
                let mut answer = Self::answer(&mut state, 201, json!({ "status": "valid" }));
                answer.location = Some(url);
                Ok(answer)
            }
            "/new-order" => {
                account.ok_or(None)?;
                let hosts: Vec<String> = payload["identifiers"]
                    .as_array()
                    .map(|ids| {
                        ids.iter()
                            .filter_map(|i| i["value"].as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                state.seen.orders.push(hosts.clone());
                let host = hosts.first().cloned().unwrap_or_default();
                let order_url = Self::url(&mut state, "order");
                let authz_url = Self::url(&mut state, "authz");
                let token = format!("token{}", state.next);
                state.authzs.insert(
                    authz_url.clone(),
                    Authz {
                        host: host.clone(),
                        token,
                        status: "pending".to_owned(),
                        error: None,
                    },
                );
                let order = Order {
                    host,
                    status: "pending".to_owned(),
                    authz: authz_url,
                    certificate: None,
                };
                let finalize = order_url.replace("/order/", "/finalize/");
                let body = Self::order_json(&order, &finalize);
                state.orders.insert(order_url.clone(), order);
                let mut answer = Self::answer(&mut state, 201, body);
                answer.location = Some(order_url);
                Ok(answer)
            }
            p if p.starts_with("/order/") => {
                let finalize = url.replace("/order/", "/finalize/");
                let body = state
                    .orders
                    .get(url)
                    .map(|o| Self::order_json(o, &finalize))
                    .ok_or(None)?;
                Ok(Self::answer(&mut state, 200, body))
            }
            p if p.starts_with("/authz/") => {
                if payload.get("status") == Some(&json!("deactivated")) {
                    state.seen.deactivated.push(url.to_owned());
                    if let Some(authz) = state.authzs.get_mut(url) {
                        authz.status = "deactivated".to_owned();
                    }
                }
                let authz = state.authzs.get(url).ok_or(None)?;
                let challenges: Vec<Value> = ["http-01", "dns-01", "tls-alpn-01"]
                    .iter()
                    .map(|kind| {
                        let mut challenge = json!({
                            "type": kind,
                            "url": format!("{ORIGIN}/chall/{}/{kind}", url.rsplit('/').next().unwrap_or("")),
                            "token": authz.token,
                            "status": authz.status,
                        });
                        if *kind == "tls-alpn-01"
                            && let Some(error) = &authz.error
                        {
                            challenge["error"] = error.clone();
                        }
                        challenge
                    })
                    .collect();
                let body = json!({
                    "status": authz.status,
                    "identifier": { "type": "dns", "value": authz.host },
                    "challenges": challenges,
                });
                Ok(Self::answer(&mut state, 200, body))
            }
            p if p.starts_with("/chall/") => {
                let mut parts = p.trim_start_matches("/chall/").split('/');
                let (id, kind) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                state.seen.responded.push(kind.to_owned());
                let authz_url = format!("{ORIGIN}/authz/{id}");
                let valid = kind == "tls-alpn-01" && !invalid_challenge;
                if let Some(authz) = state.authzs.get_mut(&authz_url) {
                    if valid {
                        authz.status = "valid".to_owned();
                    } else {
                        authz.status = "invalid".to_owned();
                        authz.error = Some(json!({
                            "type": "urn:ietf:params:acme:error:incorrectResponse",
                            "detail": "the acmeIdentifier did not match",
                        }));
                    }
                }
                let status = if valid { "processing" } else { "invalid" };
                for order in state.orders.values_mut().filter(|o| o.authz == authz_url) {
                    order.status = if valid { "ready" } else { "invalid" }.to_owned();
                }
                Ok(Self::answer(
                    &mut state,
                    200,
                    json!({ "type": kind, "url": url, "status": status }),
                ))
            }
            p if p.starts_with("/finalize/") => {
                let order_url = url.replace("/finalize/", "/order/");
                let csr = payload["csr"].as_str().unwrap_or("");
                let der = {
                    use base64::Engine as _;
                    base64::engine::general_purpose::URL_SAFE_NO_PAD
                        .decode(csr)
                        .map_err(|_| None)?
                };
                let mut request = rcgen::CertificateSigningRequestParams::from_der(&der.into()).map_err(|_| None)?;
                let host = state.orders.get(&order_url).map(|o| o.host.clone()).ok_or(None)?;
                let names: Vec<String> = request
                    .params
                    .subject_alt_names
                    .iter()
                    .filter_map(|san| match san {
                        rcgen::SanType::DnsName(name) => Some(name.to_string()),
                        _ => None,
                    })
                    .collect();
                if names != [host.clone()] {
                    return Ok(Self::problem(&mut state, 400, "badCSR", "names"));
                }
                let now = time::OffsetDateTime::now_utc();
                request.params.not_before = now - time::Duration::minutes(1);
                request.params.not_after = now + state.validity;
                request.params.use_authority_key_identifier_extension = true;
                state.next += 1;
                request.params.serial_number = Some(rcgen::SerialNumber::from(state.next.to_be_bytes().to_vec()));
                let leaf = request.signed_by(&self.issuer).map_err(|_| None)?;
                let chain = format!("{}{}", leaf.pem(), self.issuer_pem);
                let cert_url = Self::url(&mut state, "cert");
                state.certs.insert(cert_url.clone(), chain);
                let finalize = url.to_owned();
                let order = state.orders.get_mut(&order_url).ok_or(None)?;
                order.status = "valid".to_owned();
                order.certificate = Some(cert_url);
                let body = Self::order_json(order, &finalize);
                Ok(Self::answer(&mut state, 200, body))
            }
            p if p.starts_with("/cert/") => {
                let chain = state.certs.get(url).cloned().ok_or(None)?;
                let mut answer = Self::answer(&mut state, 200, Value::Null);
                answer.body = chain.into_bytes();
                Ok(answer)
            }
            "/revoke" => {
                use base64::Engine as _;
                let der = base64::engine::general_purpose::URL_SAFE_NO_PAD
                    .decode(payload["certificate"].as_str().unwrap_or(""))
                    .map_err(|_| None)?;
                let reason = payload["reason"].as_u64().unwrap_or(0) as u8;
                state.seen.revoked.push((der, reason));
                Ok(Self::answer(&mut state, 200, Value::Null))
            }
            _ => Ok(Self::problem(&mut state, 404, "malformed", "unknown")),
        }
    }
}

impl Transport for FakeCa {
    fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, TransportError>> {
        Box::pin(async move {
            if !request.url.starts_with(&format!("{ORIGIN}/")) {
                return Err(TransportError::Failed("the egress policy refused the host".to_owned()));
            }
            match self.handle(request) {
                Ok(answer) => Ok(answer),
                Err(Some(Fault::Hang)) => {
                    tokio::time::sleep(self.hang).await;
                    Err(TransportError::Timeout)
                }
                Err(_) => Err(TransportError::Failed("the fake CA could not answer".to_owned())),
            }
        })
    }
}
