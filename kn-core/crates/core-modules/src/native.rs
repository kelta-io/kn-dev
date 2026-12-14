//! Native module calls (kn-dev spec p4/07 C14–C17). **Security path** (CODEOWNERS; kn-dev
//! CLAUDE.md rule 10): module-host code.
//!
//! A distribution module whose capability is `runtime: native` (spec p4/01 C7: code of the
//! platform, deployed by the operator) is called with the same signed call as an `http` one, at
//! its **native address**: bootstrap config, `KN_NATIVE_MODULE_URLS` ([`NativeAddresses`], C16).
//!
//! - **Not through `kn-egress`** (C15): `kn-egress` guards tenant-chosen destinations, and a native
//!   address is the operator's (the loopback of `kn serve` among them). The call follows no
//!   redirect, connects within `modules.calls.connect-timeout-ms`, ends at the call's deadline and
//!   reads at most the call kind's cap.
//! - **Signed for the native base** (C15): spec p4/02 C8's claims with `aud` the native base
//!   `kn-native://<id>`, `htu` the native base followed by the path below the native address and
//!   the query exactly as sent, and `sub` the module id ([`bind`]). No `Kn-Access-Token`, so no
//!   `ath`: a native module has no install and no principal. A native base is never an `https`
//!   URL, so a native assertion never passes an `http` module's `aud` check, nor the reverse.
//! - **One platform-scope call** ([`Scope::Platform`]): a `platform` credential type's test has no
//!   tenant, so its assertion has no `tenant_id` or `tenant_slug` and carries `scope: "platform"`;
//!   `kn-jose` binds it only for `POST /credential-tests/{type}`.
//! - **Admission** (C17, [`admit`]): a non-withdrawn distribution version of the module declares
//!   the capability natively and this process has its address. The caller checked the tenant is
//!   `ACTIVE` (a platform-scope call has none). A native module has no install, no breaker and no
//!   health probe.
//!
//! Bodies are the caller's ([`crate::ports::Sensitive`] for a port call, an opened secret for a
//! credential test): nothing here logs a body, a header value or an address.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use http::Method;
use http::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use kn_egress::{EgressError, Limits, Response};
use kn_jose::call::{
    CallClaims, CallSubject, Caller, OutgoingCall, is_module_id, native_base, path_escapes, request_url,
};
use kn_settings::Settings;
use serde_json::Value;
use uuid::Uuid;

use crate::call::{Body, CallError, IDEMPOTENCY_KEY, TRACEPARENT};
use crate::ring::Purpose;
use crate::signing::Rings;
use crate::store::{Origin, Version};
use crate::token::Metrics;

/// The native addresses' bootstrap variable (C16).
pub const ADDRESSES_VAR: &str = "KN_NATIVE_MODULE_URLS";

/// Why `KN_NATIVE_MODULE_URLS` does not parse. It never carries a URL.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AddressesError {
    /// An entry is not `<module id>=<url>`.
    #[error("entry {0} is not <module id>=<url>")]
    Entry(usize),
    /// An entry's module id is not one.
    #[error("entry {0} does not name a module id")]
    ModuleId(usize),
    /// A module id is listed twice.
    #[error("entry {0} names a module listed before")]
    Duplicate(usize),
    /// An entry's URL is not an absolute `http` or `https` URL without userinfo, query or fragment.
    #[error("entry {0} is not an absolute http:// or https:// URL without userinfo, query or fragment")]
    Url(usize),
}

/// Where each native module is reached (C16): module id to its address, stored without a trailing
/// `/`. Fixed for the life of the process (rule 6: an address is a deploy fact).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NativeAddresses(BTreeMap<String, String>);

impl NativeAddresses {
    /// No native module.
    pub fn none() -> Self {
        Self::default()
    }

    /// `KN_NATIVE_MODULE_URLS`: comma-separated `<module id>=<url>`, each id once. A blank value
    /// is no entry; a blank entry between commas is refused.
    ///
    /// # Errors
    /// The first bad entry, by its 1-based position.
    pub fn parse(value: &str) -> Result<Self, AddressesError> {
        let mut addresses = BTreeMap::new();
        if value.trim().is_empty() {
            return Ok(Self(addresses));
        }
        for (index, entry) in value.split(',').enumerate() {
            let position = index + 1;
            let (id, url) = entry.trim().split_once('=').ok_or(AddressesError::Entry(position))?;
            let (id, url) = (id.trim(), url.trim());
            if !is_module_id(id) {
                return Err(AddressesError::ModuleId(position));
            }
            let address = address(url).ok_or(AddressesError::Url(position))?;
            if addresses.insert(id.to_owned(), address).is_some() {
                return Err(AddressesError::Duplicate(position));
            }
        }
        Ok(Self(addresses))
    }

    /// The addresses of `entries`, each checked as [`Self::parse`] checks one.
    ///
    /// # Errors
    /// The first bad entry.
    pub fn of<'a>(entries: impl IntoIterator<Item = (&'a str, &'a str)>) -> Result<Self, AddressesError> {
        let joined: Vec<String> = entries.into_iter().map(|(id, url)| format!("{id}={url}")).collect();
        Self::parse(&joined.join(","))
    }

    /// The address of `module_id`, when this process has one.
    pub fn get(&self, module_id: &str) -> Option<&str> {
        self.0.get(module_id).map(String::as_str)
    }

    /// The module ids listed.
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    /// `true` without any entry.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// An absolute `http`/`https` URL with a host and no userinfo, query or fragment, as it is
/// stored: its serialization without a trailing `/`.
fn address(value: &str) -> Option<String> {
    if value.contains('?') || value.contains('#') {
        return None;
    }
    let url = url::Url::parse(value).ok()?;
    let fits = matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some_and(|host| !host.is_empty())
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none();
    fits.then(|| url.as_str().trim_end_matches('/').to_owned())
}

/// Whom a native call is for (C15).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope<'a> {
    /// A tenant: `tenant_id` and `tenant_slug`.
    Tenant {
        /// The tenant id.
        id: Uuid,
        /// Its slug.
        slug: &'a str,
    },
    /// The one platform-scope call: a `platform` credential type's test.
    Platform,
}

/// One native call.
#[derive(Clone, Debug)]
pub struct NativeRequest<'a> {
    /// The module called.
    pub module_id: &'a str,
    /// Its tenant, or the platform.
    pub scope: Scope<'a>,
    /// The method.
    pub method: Method,
    /// The path below the native address, starting with `/`.
    pub path: &'a str,
    /// The query, without `?`, exactly as it goes on the request line.
    pub query: Option<&'a str>,
    /// The body.
    pub body: Option<Body<'a>>,
    /// `Idempotency-Key`.
    pub idempotency_key: Option<&'a str>,
    /// The `caller` claim.
    pub caller: Option<Caller>,
    /// The trace context.
    pub traceparent: Option<&'a str>,
    /// The `route` claim of a platform module's route call (kn-dev spec p5/17 C20), with the
    /// caller's allowlisted headers below; `None` on every other call.
    pub route: Option<kn_jose::call::RouteClaim>,
    /// The caller's headers a route call forwards (spec p4/06 C14's `required` allowlist). A
    /// name the client sets itself ([`crate::call::RESERVED`]) is dropped.
    pub headers: Vec<(http::HeaderName, HeaderValue)>,
}

/// C15: the claims of `request`, issued at `iat` for `lifetime_seconds`, with `jti`: `aud` the
/// native base, `htu` the native base and the path and query as sent, `sub` the module id, no
/// `ath`. A platform-scope call has no tenant claims and `scope: "platform"`.
///
/// # Errors
/// [`CallError::Invalid`]: the module id is not one, the path escapes the address, or a
/// platform-scope call is not `POST /credential-tests/{type}` without a query.
pub fn bind(
    issuer: &str,
    request: &NativeRequest<'_>,
    iat: i64,
    lifetime_seconds: i64,
    jti: String,
) -> Result<CallClaims, CallError> {
    let base = native_base(request.module_id).ok_or(CallError::Invalid)?;
    if !request.path.starts_with('/') || path_escapes(request.path) || request.query.is_some_and(|q| q.contains('#')) {
        return Err(CallError::Invalid);
    }
    let method = request.method.as_str().to_ascii_uppercase();
    let (body, content_type): (&[u8], Option<&str>) = match &request.body {
        Some(body) => (&body.bytes, Some(body.content_type)),
        None => (&[], None),
    };
    let outgoing = OutgoingCall {
        method: &method,
        base_url: &base,
        path: request.path,
        query: request.query,
        body,
        content_type,
        idempotency_key: request.idempotency_key,
        access_token: None,
        principal_token: None,
    };
    match request.scope {
        Scope::Tenant { id, slug } => {
            let tenant_id = id.to_string();
            let subject = CallSubject {
                issuer,
                install_id: request.module_id,
                tenant_id: &tenant_id,
                tenant_slug: slug,
                caller: request.caller.clone(),
                route: request.route.clone(),
            };
            let claims = CallClaims::bind(subject, &outgoing, iat, lifetime_seconds, jti);
            // Spec p4/06 C15 (M14): a `route` claim exactly on a route path.
            if !claims.route_matches_path() {
                return Err(CallError::Invalid);
            }
            Ok(claims)
        }
        Scope::Platform if request.route.is_some() => Err(CallError::Invalid),
        Scope::Platform => {
            CallClaims::bind_platform(issuer, &outgoing, iat, lifetime_seconds, jti).map_err(|_| CallError::Invalid)
        }
    }
}

/// The URL a native call goes to: the address, the path below it and `?query`.
pub fn target(address: &str, path: &str, query: Option<&str>) -> String {
    request_url(address, path, query)
}

/// The reqwest client of one connect timeout: rebuilt when `modules.calls.connect-timeout-ms`
/// changes, so the setting holds on the next call (it is read per call, never cached apart from
/// the client it built).
struct Clients {
    connect: Duration,
    client: reqwest::Client,
}

fn client(connect: Duration) -> Result<reqwest::Client, CallError> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(connect)
        .build()
        .map_err(|_| CallError::Signing)
}

/// The client of every native call: the addresses, the `module-call` ring and the settings.
#[derive(Clone)]
pub struct NativeClient {
    addresses: Arc<NativeAddresses>,
    rings: Rings,
    settings: Settings,
    metrics: Metrics,
    clients: Arc<Mutex<Option<Clients>>>,
}

impl std::fmt::Debug for NativeClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeClient")
            .field("modules", &self.addresses.ids().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl NativeClient {
    /// The client of `addresses`, signing with `rings`.
    pub fn new(addresses: NativeAddresses, rings: Rings, settings: Settings, metrics: Metrics) -> Self {
        Self {
            addresses: Arc::new(addresses),
            rings,
            settings,
            metrics,
            clients: Arc::new(Mutex::new(None)),
        }
    }

    /// The `module-call` rings this client signs with: kn-core's record-access check (kn-dev spec
    /// p6/04 C6) verifies a forwarded assertion with their published keys.
    pub fn rings(&self) -> &Rings {
        &self.rings
    }

    /// The addresses.
    pub fn addresses(&self) -> &NativeAddresses {
        &self.addresses
    }

    /// The client of native calls for `connect` (no redirect, no proxy): an installed native
    /// version's route call sends on it (kn-dev spec p5/14 C2).
    ///
    /// # Errors
    /// [`CallError::Signing`] when the client cannot be built.
    pub fn http(&self, connect: Duration) -> Result<reqwest::Client, CallError> {
        let mut clients = self.clients.lock().map_err(|_| CallError::Signing)?;
        if let Some(clients) = clients.as_ref().filter(|c| c.connect == connect) {
            return Ok(clients.client.clone());
        }
        let built = client(connect)?;
        *clients = Some(Clients {
            connect,
            client: built.clone(),
        });
        Ok(built)
    }

    /// The URL, headers and body of `request`, signed (C15).
    fn prepare(&self, request: &NativeRequest<'_>) -> Result<(String, HeaderMap, Option<Bytes>), CallError> {
        let address = self
            .addresses
            .get(request.module_id)
            .ok_or(CallError::Egress(EgressError::Unreachable))?;
        let platform = self.settings.platform();
        let issuer = crate::call::issuer(&platform).ok_or(CallError::Signing)?;
        let lifetime = crate::call::lifetime(&platform);
        let ring = self.rings.ring(Purpose::ModuleCall).ok_or(CallError::Signing)?;
        let claims = bind(
            &issuer,
            request,
            jiff::Timestamp::now().as_second(),
            lifetime,
            Uuid::new_v4().to_string(),
        )?;
        let assertion = claims.sign(ring.current()).map_err(|_| CallError::Signing)?;
        self.metrics.signed(Purpose::ModuleCall);
        let url = target(address, request.path, request.query);
        let mut headers = HeaderMap::new();
        for (name, value) in &request.headers {
            if !crate::call::RESERVED.contains(&name.as_str()) {
                headers.append(name.clone(), value.clone());
            }
        }
        if request.route.is_some() {
            // Spec p4/06 C14, C16: a module answers a route call unencoded.
            headers.insert(http::header::ACCEPT_ENCODING, HeaderValue::from_static("identity"));
        }
        let mut authorization = HeaderValue::try_from(format!("Bearer {assertion}")).map_err(|_| CallError::Invalid)?;
        authorization.set_sensitive(true);
        drop(assertion);
        headers.insert(AUTHORIZATION, authorization);
        if let Some(key) = request.idempotency_key {
            headers.insert(
                IDEMPOTENCY_KEY,
                HeaderValue::try_from(key).map_err(|_| CallError::Invalid)?,
            );
        }
        if let Some(traceparent) = request.traceparent {
            headers.insert(
                TRACEPARENT,
                HeaderValue::try_from(traceparent).map_err(|_| CallError::Invalid)?,
            );
        }
        let body = match &request.body {
            Some(body) => {
                headers.insert(
                    CONTENT_TYPE,
                    HeaderValue::try_from(body.content_type).map_err(|_| CallError::Invalid)?,
                );
                Some(body.bytes.clone())
            }
            None => None,
        };
        Ok((url, headers, body))
    }

    /// Signs and sends `request` within `limits` (`connect` the connection's deadline, `total` the
    /// call's, `max_body` the answer's cap): the answer, or why there is none, as an `http` call's
    /// ([`CallError`]), so each call kind maps it as it maps an `http` one. A module without an
    /// address here is [`CallError::Egress`] `Unreachable`; callers check [`admit`] first.
    pub async fn send(&self, request: NativeRequest<'_>, limits: Limits) -> Result<Response, CallError> {
        let (url, headers, body) = self.prepare(&request)?;
        let http = self.http(limits.connect)?;
        exchange(&http, request.method.clone(), &url, headers, body, limits).await
    }

    /// Kn-dev spec p4/16: [`Self::send`] of a platform module's `responseMode: stream` route
    /// call: the head within `limits.head`, then the body streamed, never collected, under
    /// `limits` (`idle`, `total`, `max_body`; a `Content-Length` over `max_body` is
    /// [`EgressError::TooLarge`] before any byte), as `kn-egress`'s streaming send bounds it.
    ///
    /// # Errors
    /// [`CallError`], as an `http` call's.
    pub async fn send_streaming(
        &self,
        request: NativeRequest<'_>,
        limits: kn_egress::StreamLimits,
    ) -> Result<kn_egress::Streamed, CallError> {
        let (url, headers, body) = self.prepare(&request)?;
        let http = self.http(limits.connect)?;
        let mut builder = http.request(request.method.clone(), &url).headers(headers);
        if let Some(body) = body {
            builder = builder.body(body);
        }
        let started = tokio::time::Instant::now();
        let head = limits.total.map_or(limits.head, |total| total.min(limits.head));
        let answer = tokio::time::timeout(head, builder.send())
            .await
            .map_err(|_| CallError::Egress(EgressError::Timeout))?
            .map_err(failure)?;
        kn_egress::streamed_answer(answer, limits, started).map_err(CallError::Egress)
    }
}

/// Sends one prepared native request on `http` (no redirect, its connect timeout) and reads the
/// answer within `limits`: the whole exchange ends at `limits.total`, and an answer over
/// `limits.max_body` is [`EgressError::TooLarge`].
pub(crate) async fn exchange(
    http: &reqwest::Client,
    method: Method,
    url: &str,
    headers: HeaderMap,
    body: Option<Bytes>,
    limits: Limits,
) -> Result<Response, CallError> {
    let mut builder = http.request(method, url).headers(headers);
    if let Some(body) = body {
        builder = builder.body(body);
    }
    let call = async move {
        let mut response = builder.send().await.map_err(failure)?;
        let status = response.status();
        let headers = response.headers().clone();
        let mut read = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(failure)? {
            if read.len() + chunk.len() > limits.max_body {
                return Err(CallError::Egress(EgressError::TooLarge));
            }
            read.extend_from_slice(&chunk);
        }
        Ok(Response {
            status,
            headers,
            body: Bytes::from(read),
        })
    };
    tokio::time::timeout(limits.total, call)
        .await
        .unwrap_or(Err(CallError::Egress(EgressError::Timeout)))
}

/// A transport failure as an `http` call's: a timeout, else no connection.
fn failure(error: reqwest::Error) -> CallError {
    if error.is_timeout() {
        CallError::Egress(EgressError::Timeout)
    } else if error.is_body() || error.is_decode() {
        CallError::Egress(EgressError::Protocol)
    } else {
        CallError::Egress(EgressError::Unreachable)
    }
}

/// The non-withdrawn distribution version of `module_id` with its manifest, read per call in one
/// labelled platform read (nothing is cached: a seed on one replica holds for the next call on
/// every replica).
///
/// # Errors
/// The read's, as text.
pub async fn distribution(state: &crate::api::ModulesState, module_id: &str) -> Result<Option<Version>, String> {
    distribution_in(state.db(), module_id).await
}

/// [`distribution`] on `db`.
///
/// # Errors
/// The read's, as text.
pub async fn distribution_in(db: &kn_db::Db, module_id: &str) -> Result<Option<Version>, String> {
    let mut ptx = db
        .begin_platform_read(crate::store::REGISTRY_READ)
        .await
        .map_err(|e| e.to_string())?;
    let found = crate::store::platform::distribution_of(&mut ptx, module_id)
        .await
        .map_err(|e| e.to_string())?;
    ptx.commit().await.map_err(|e| e.to_string())?;
    Ok(found)
}

/// A native capability of a distribution module's manifest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capability<'a> {
    /// `actions[key]`.
    Action(&'a str),
    /// `jobs[key]`.
    Job(&'a str),
    /// Any native capability: what owning a testable credential type needs (C23).
    Any,
}

/// Whether `manifest` declares `capability` with `runtime: native`.
pub fn declares(manifest: &Value, capability: Capability<'_>) -> bool {
    let native = |entry: &Value| entry.get("runtime").and_then(Value::as_str) == Some("native");
    let keyed = |list: &str, key: &str| {
        manifest
            .get(list)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .any(|entry| entry.get("key").and_then(Value::as_str) == Some(key) && native(entry))
    };
    match capability {
        Capability::Action(key) => keyed("actions", key),
        Capability::Job(key) => keyed("jobs", key),
        Capability::Any => {
            ["actions", "jobs"].iter().any(|list| {
                manifest
                    .get(*list)
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .any(native)
            }) || manifest
                .get("provides")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|entry| entry.get("operations").and_then(Value::as_array))
                .flatten()
                .any(native)
        }
    }
}

/// Why a native call is not admitted (C17): the caller maps it to its own unavailability
/// (`Module.Unavailable` `not deployed`, a transient `MODULE_UNAVAILABLE` run,
/// `503 PORT_PROVIDER_UNAVAILABLE` `not-deployed`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("not deployed")]
pub struct NotDeployed;

/// C17: a native call of `capability` of `module_id` is admitted when `version` is a
/// non-withdrawn distribution version of the module that declares it natively, and `client` has
/// the module's address.
///
/// # Errors
/// [`NotDeployed`].
pub fn admit(
    client: Option<&NativeClient>,
    version: Option<&Version>,
    module_id: &str,
    capability: Capability<'_>,
) -> Result<(), NotDeployed> {
    admit_at(client.map(NativeClient::addresses), version, module_id, capability)
}

/// [`admit`] with this process's `addresses`.
///
/// # Errors
/// [`NotDeployed`].
pub fn admit_at(
    addresses: Option<&NativeAddresses>,
    version: Option<&Version>,
    module_id: &str,
    capability: Capability<'_>,
) -> Result<(), NotDeployed> {
    let version = version
        .filter(|v| v.module_id == module_id && v.origin == Origin::Distribution && !v.withdrawn)
        .ok_or(NotDeployed)?;
    if !version
        .manifest
        .as_ref()
        .is_some_and(|manifest| declares(manifest, capability))
    {
        return Err(NotDeployed);
    }
    addresses
        .filter(|addresses| addresses.get(module_id).is_some())
        .map(|_| ())
        .ok_or(NotDeployed)
}

#[cfg(test)]
mod tests;
