//! URL clients (kn-dev spec p8/07 C7–C10): a `client_id` that is the `https` URL of the client's
//! own OAuth Client ID Metadata Document. Such a client is never looked up in `identity.clients`
//! or among connected apps; kn-identity fetches its document at the authorize endpoint only,
//! through `kn-egress`, public addresses only, bounded and cached per replica.
//!
//! No log line or span holds a `client_id`'s path or a document body (C16): [`log_id`] is the
//! one spelling a log may use.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ::url::Url;
use http::HeaderMap;
use http::header::{ACCEPT, CACHE_CONTROL, CONTENT_TYPE, HeaderValue};
use kn_egress::{Egress, Limits, Policy, Request};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::watch;

use super::{Client, ClientType, RedirectRule, UrlLink, raw_authority, strict_parse};
use crate::settings::DocumentFetch;

/// The longest `client_id` of a URL client (C7).
pub const MAX_CLIENT_ID_CHARS: usize = 512;
/// The longest `client_name`, after trimming (C9).
pub const MAX_NAME_CHARS: usize = 100;
/// The most `redirect_uris` a document may list (C9).
pub const MAX_REDIRECT_URIS: usize = 10;
/// A document's freshness without `Cache-Control` (C8).
pub const DEFAULT_FRESHNESS: Duration = Duration::from_secs(300);
/// The shortest freshness, `no-store` included (C8).
pub const MIN_FRESHNESS: Duration = Duration::from_secs(60);
/// The per-host fetch window (C8: fetches per minute).
const WINDOW: Duration = Duration::from_secs(60);

/// Whether `client_id` names a URL client (C7): it starts with `https://`.
pub fn is_url_client(client_id: &str) -> bool {
    client_id.starts_with("https://")
}

/// The one spelling of a client id a log line may hold (C16): a URL client's scheme and host,
/// never its path; any other id as it is (a platform id holds no `/`, a connected app's is
/// `kca_…`).
pub fn log_id(client_id: &str) -> String {
    if !is_url_client(client_id) {
        return client_id.to_owned();
    }
    match shape(client_id) {
        Some(host) => format!("https://{host}/…"),
        None => "https://…".to_owned(),
    }
}

/// C7's shape of a URL client's id: at most 512 characters; `https`; a lower-case DNS host name
/// of at least two labels (no IP literal, no `localhost`, no trailing dot); no userinfo, port,
/// query or fragment; a path longer than `/` with no dot segment and no `\` or percent-encoded
/// `/`, `\` or `.`; spelled as the URL parser spells it. `Some(host)` when it passes.
pub fn shape(client_id: &str) -> Option<String> {
    if client_id.chars().count() > MAX_CLIENT_ID_CHARS || !is_url_client(client_id) {
        return None;
    }
    if !client_id.bytes().all(|b| (0x21..0x7f).contains(&b)) {
        return None;
    }
    let authority = raw_authority(client_id);
    let path = &client_id["https://".len() + authority.len()..];
    if authority.contains(['@', ':', '[']) || !path.starts_with('/') || path.len() < 2 || path.contains(['?', '#']) {
        return None;
    }
    if !dns_host(authority) {
        return None;
    }
    if path.contains('\\') {
        return None;
    }
    let lower = path.to_ascii_lowercase();
    if lower.contains("%2f") || lower.contains("%5c") || lower.contains("%2e") {
        return None;
    }
    if path.split('/').any(|segment| segment == "." || segment == "..") {
        return None;
    }
    let parsed = Url::parse(client_id).ok()?;
    (parsed.as_str() == client_id).then(|| authority.to_owned())
}

/// A lower-case DNS host name of at least two labels, none of them empty; not an IPv4 literal
/// (its last label is not all digits), not `localhost` or below it.
fn dns_host(host: &str) -> bool {
    let labels: Vec<&str> = host.split('.').collect();
    labels.len() >= 2
        && host.len() <= 253
        && labels.iter().all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
        && !labels.last().is_some_and(|tld| tld.bytes().all(|b| b.is_ascii_digit()))
        && labels.last() != Some(&"localhost")
}

/// Whether `host` passes one `allowed-hosts` list (C7, C17): empty is any host; `example.com`
/// is that host; `*.example.com` is a host below it on a label boundary, not the host itself.
pub fn host_allowed(host: &str, patterns: &[String]) -> bool {
    patterns.is_empty()
        || patterns.iter().any(|pattern| match pattern.strip_prefix("*.") {
            Some(base) => below(host, base),
            None => host.eq_ignore_ascii_case(pattern),
        })
}

/// `host` is a subdomain of `base` on a label boundary.
fn below(host: &str, base: &str) -> bool {
    host.len() > base.len() + 1
        && host[host.len() - base.len()..].eq_ignore_ascii_case(base)
        && host.as_bytes()[host.len() - base.len() - 1] == b'.'
}

/// `host` is `site` or below it (C10's host rule).
fn on_site(site: &str, host: &str) -> bool {
    host == site || below(host, site)
}

/// Why a URL client is refused before or by its fetch, and the outcome it counts (C15, C16).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// A document fetched and valid.
    Ok,
    /// A document served from the cache.
    Cached,
    /// The fetch failed: refused by egress, an error, a status other than `200`, a body that is
    /// not JSON or over the cap.
    FetchFailed,
    /// The id's shape or the document's checks failed.
    Invalid,
    /// The host is outside `allowed-hosts`.
    NotAllowed,
    /// URL clients are off for the tenant.
    Disabled,
    /// A concurrency or rate bound was reached: nothing fetched.
    Busy,
}

impl Outcome {
    /// Every outcome.
    pub const ALL: [Self; 7] = [
        Self::Ok,
        Self::Cached,
        Self::FetchFailed,
        Self::Invalid,
        Self::NotAllowed,
        Self::Disabled,
        Self::Busy,
    ];

    /// The metric label.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Cached => "cached",
            Self::FetchFailed => "fetch-failed",
            Self::Invalid => "invalid",
            Self::NotAllowed => "not-allowed",
            Self::Disabled => "disabled",
            Self::Busy => "busy",
        }
    }
}

/// C7's checks that need no fetch: the shape, the tenant's setting and both host lists. The host
/// on success. The token endpoint and every refresh run this alone (C13).
///
/// # Errors
///
/// The outcome to count: `invalid`, `disabled` or `not-allowed`.
pub fn admit(
    client_id: &str,
    enabled: bool,
    platform_hosts: &[String],
    tenant_hosts: &[String],
) -> Result<String, Outcome> {
    let host = shape(client_id).ok_or(Outcome::Invalid)?;
    if !enabled {
        return Err(Outcome::Disabled);
    }
    if !host_allowed(&host, platform_hosts) || !host_allowed(&host, tenant_hosts) {
        return Err(Outcome::NotAllowed);
    }
    Ok(host)
}

/// A client document as kn-identity keeps it (C9): only what it uses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Document {
    /// The URL, equal to the document's `client_id`.
    pub client_id: String,
    /// The `client_name`, trimmed: the publisher's own claim.
    pub client_name: String,
    /// The `redirect_uris`, each allowed by C10.
    pub redirect_uris: Vec<String>,
    /// `client_uri` when it is an `https` URL on the client's site; else none (never shown).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_uri: Option<String>,
}

/// C9's checks of a fetched body for `client_id` on `host`. Unknown members are ignored.
///
/// # Errors
///
/// A short reason (never the body).
pub fn document(client_id: &str, host: &str, body: &[u8]) -> Result<Document, &'static str> {
    let value: Value = serde_json::from_slice(body).map_err(|_| "not JSON")?;
    let object = value.as_object().ok_or("not an object")?;
    if object.get("client_id").and_then(Value::as_str) != Some(client_id) {
        return Err("client_id differs from the URL");
    }
    let name = object
        .get("client_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .ok_or("no client_name")?;
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS || name.chars().any(char::is_control) {
        return Err("client_name is empty, too long or holds a control character");
    }
    let uris = object
        .get("redirect_uris")
        .and_then(Value::as_array)
        .ok_or("no redirect_uris")?;
    if uris.is_empty() || uris.len() > MAX_REDIRECT_URIS {
        return Err("redirect_uris must hold 1 to 10 values");
    }
    let mut redirect_uris = Vec::with_capacity(uris.len());
    for uri in uris {
        let uri = uri.as_str().ok_or("a redirect URI is not a string")?;
        if redirect_uris.iter().any(|u: &String| u == uri) {
            return Err("a redirect URI is listed twice");
        }
        if !redirect_uri_allowed(host, uri) {
            return Err("a redirect URI is not allowed");
        }
        redirect_uris.push(uri.to_owned());
    }
    match object.get("token_endpoint_auth_method") {
        None => {}
        Some(Value::String(method)) if method == "none" => {}
        Some(_) => return Err("token_endpoint_auth_method must be none"),
    }
    // C9 (amendment 2026-12-02): only `authorization_code` is required; every other grant listed
    // (`refresh_token`, `jwt-bearer`, one never heard of) is ignored, because `client_of` gives a
    // URL client the code and refresh grants and nothing else, whatever the document lists.
    if let Some(grants) = object.get("grant_types") {
        let grants = grants.as_array().ok_or("grant_types is not an array")?;
        let mut code = false;
        for grant in grants {
            match grant.as_str() {
                Some("authorization_code") => code = true,
                Some(_) => {}
                None => return Err("grant_types holds a value that is not a string"),
            }
        }
        if !code {
            return Err("grant_types lacks authorization_code");
        }
    }
    if let Some(types) = object.get("response_types")
        && types != &Value::Array(vec![Value::String("code".into())])
    {
        return Err("response_types must be [\"code\"]");
    }
    let client_uri = object
        .get("client_uri")
        .and_then(Value::as_str)
        .filter(|uri| {
            strict_parse(uri).is_some_and(|u| u.scheme() == "https" && u.host_str().is_some_and(|h| on_site(host, h)))
        })
        .map(str::to_owned);
    Ok(Document {
        client_id: client_id.to_owned(),
        client_name: name.to_owned(),
        redirect_uris,
        client_uri,
    })
}

/// C10: an `https` redirect URI on the client id's host or a subdomain of it, or a loopback
/// `http` one (`127.0.0.1`, `[::1]` or `localhost`, any path). Never a private-use scheme.
/// Spec p1/09a's refusals ([`strict_parse`]) apply to each.
pub fn redirect_uri_allowed(host: &str, uri: &str) -> bool {
    if loopback(uri).is_some() {
        return true;
    }
    strict_parse(uri).is_some_and(|url| url.scheme() == "https" && url.host_str().is_some_and(|h| on_site(host, h)))
}

/// A loopback `http` URI as its host literal and its path and query, without the port. For a
/// URL client `localhost` is loopback too (Q3).
fn loopback(raw: &str) -> Option<(String, String)> {
    let url = strict_parse(raw)?;
    if url.scheme() != "http" {
        return None;
    }
    let authority = raw_authority(raw);
    let host = if authority.starts_with('[') {
        authority.split_once(']').map(|(h, _)| format!("{h}]"))?
    } else {
        authority.rsplit_once(':').map_or(authority, |(h, _)| h).to_owned()
    };
    if !matches!(host.as_str(), "127.0.0.1" | "[::1]" | "localhost") {
        return None;
    }
    let rest = format!(
        "{}{}",
        url.path(),
        url.query().map(|q| format!("?{q}")).unwrap_or_default()
    );
    Some((host, rest))
}

/// Whether `asked` matches one of a URL client's `registered` redirect URIs (C10): exactly, or a
/// loopback one on any port.
pub fn redirect_matches(registered: &[String], asked: &str) -> bool {
    if registered.iter().any(|uri| uri == asked) {
        return true;
    }
    let Some(parts) = loopback(asked) else {
        return false;
    };
    registered.iter().filter_map(|uri| loopback(uri)).any(|r| r == parts)
}

/// Whether one of `redirect_uris` is loopback: such a client asks consent every time (C12).
pub fn is_loopback_redirect(uri: &str) -> bool {
    loopback(uri).is_some()
}

/// A URL client as spec p1/09a's client (C7): public, PKCE, the code and refresh grants, consent
/// always, browser-session bound, no scope; its access token lives `ttl_seconds`.
pub fn client_of(document: &Document, host: &str, ttl_seconds: u64) -> Client {
    Client {
        client_id: document.client_id.clone(),
        name: document.client_name.clone(),
        client_type: ClientType::Public,
        token_endpoint_auth_methods: Vec::new(),
        redirect_rule: RedirectRule::Exact,
        redirect_uris: document.redirect_uris.clone(),
        scopes: Vec::new(),
        require_pkce: true,
        access_token_ttl_seconds: ttl_seconds,
        id_token_ttl_seconds: ttl_seconds,
        api_access: false,
        id_token_claims: Vec::new(),
        refresh_tokens: true,
        post_logout_redirect_rule: None,
        post_logout_redirect_uris: Vec::new(),
        refresh_token_cookie: false,
        first_party: false,
        require_dpop: false,
        device_grant: false,
        browser_session_bound: true,
        app: None,
        consent: true,
        url: Some(UrlLink {
            host: host.to_owned(),
            name: document.client_name.clone(),
        }),
    }
}

/// How long a valid document is kept (C8): `Cache-Control: max-age` clamped to
/// 60–`cache_max`; `no-store` 60 s; no header 300 s (clamped too).
pub fn freshness(headers: &HeaderMap, cache_max: Duration) -> Duration {
    let ceiling = cache_max.max(MIN_FRESHNESS);
    let mut no_store = false;
    let mut max_age = None;
    for value in headers.get_all(CACHE_CONTROL) {
        let Ok(value) = value.to_str() else { continue };
        for directive in value.split(',') {
            let directive = directive.trim().to_ascii_lowercase();
            if directive == "no-store" {
                no_store = true;
            } else if let Some(age) = directive.strip_prefix("max-age=") {
                max_age = age.trim_matches('"').parse::<u64>().ok().or(max_age);
            }
        }
    }
    if no_store {
        return MIN_FRESHNESS;
    }
    max_age
        .map_or(DEFAULT_FRESHNESS, Duration::from_secs)
        .clamp(MIN_FRESHNESS, ceiling)
}

type Answer = Result<Arc<Document>, Outcome>;

struct Entry {
    answer: Answer,
    until: Instant,
    tick: u64,
}

#[derive(Default)]
struct State {
    entries: HashMap<String, Entry>,
    order: BTreeMap<u64, String>,
    tick: u64,
    inflight: HashMap<String, watch::Receiver<Option<Answer>>>,
    active: usize,
    per_host: HashMap<String, usize>,
    window: HashMap<String, VecDeque<Instant>>,
}

impl State {
    fn touch(&mut self, url: &str) {
        self.tick += 1;
        let tick = self.tick;
        if let Some(entry) = self.entries.get_mut(url) {
            self.order.remove(&entry.tick);
            entry.tick = tick;
            self.order.insert(tick, url.to_owned());
        }
    }

    fn insert(&mut self, url: &str, answer: Answer, until: Instant, cap: usize) {
        if let Some(old) = self.entries.remove(url) {
            self.order.remove(&old.tick);
        }
        self.tick += 1;
        self.order.insert(self.tick, url.to_owned());
        self.entries.insert(
            url.to_owned(),
            Entry {
                answer,
                until,
                tick: self.tick,
            },
        );
        while self.entries.len() > cap.max(1) {
            let Some((_, oldest)) = self.order.pop_first() else {
                break;
            };
            self.entries.remove(&oldest);
        }
    }

    fn release(&mut self, host: &str) {
        self.active = self.active.saturating_sub(1);
        if let Some(count) = self.per_host.get_mut(host) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.per_host.remove(host);
            }
        }
    }
}

/// The per-replica document fetcher and cache (C8). The cache is a copy of third parties'
/// public documents, not configuration (rule 3 does not apply).
pub struct Documents {
    egress: Egress,
    state: Arc<Mutex<State>>,
    fetches: Arc<AtomicUsize>,
    /// Tests: the port the fetch dials instead of 443 (a client id has no port).
    port: Option<u16>,
}

impl std::fmt::Debug for Documents {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Documents").finish_non_exhaustive()
    }
}

impl Documents {
    /// A fetcher over `egress` (the process's roots and resolver).
    pub fn new(egress: Egress) -> Self {
        Self {
            egress,
            state: Arc::new(Mutex::new(State::default())),
            fetches: Arc::new(AtomicUsize::new(0)),
            port: None,
        }
    }

    /// Tests: dial `port` in place of 443.
    #[cfg(test)]
    pub(crate) fn on_port(mut self, port: u16) -> Self {
        self.port = Some(port);
        self
    }

    /// Tests: a fresh cache entry for `document`, as if it were fetched.
    #[cfg(test)]
    pub(crate) fn seed(&self, document: Document) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let url = document.client_id.clone();
        state.insert(
            &url,
            Ok(Arc::new(document)),
            Instant::now() + Duration::from_secs(3_600),
            100_000,
        );
    }

    /// The fetches started so far.
    pub fn fetches(&self) -> usize {
        self.fetches.load(Ordering::SeqCst)
    }

    /// The client of `client_id` for an authorize request: C7's checks ([`admit`]), then the
    /// document from the cache or one fetch (C8, C9). Each lookup counts one outcome.
    ///
    /// # Errors
    ///
    /// The outcome that refused the client.
    #[allow(clippy::too_many_arguments)]
    pub async fn client(
        &self,
        client_id: &str,
        enabled: bool,
        platform_hosts: &[String],
        tenant_hosts: &[String],
        knobs: &DocumentFetch,
        policy: Option<Policy>,
        ttl_seconds: u64,
    ) -> Result<Client, Outcome> {
        let answer = match admit(client_id, enabled, platform_hosts, tenant_hosts) {
            Ok(host) => self
                .document(client_id, &host, knobs, policy)
                .await
                .map(|(document, outcome)| (client_of(&document, &host, ttl_seconds), outcome)),
            Err(outcome) => Err(outcome),
        };
        let outcome = match &answer {
            Ok((_, outcome)) | Err(outcome) => *outcome,
        };
        crate::metrics::client_document(outcome.as_str());
        if outcome != Outcome::Ok && outcome != Outcome::Cached {
            tracing::info!(client = %log_id(client_id), outcome = outcome.as_str(), "URL client refused");
        }
        answer.map(|(client, _)| client)
    }

    /// The document of `client_id` (already admitted, on `host`) and whether it was fetched now
    /// (`ok`) or not (`cached`).
    async fn document(
        &self,
        client_id: &str,
        host: &str,
        knobs: &DocumentFetch,
        policy: Option<Policy>,
    ) -> Result<(Arc<Document>, Outcome), Outcome> {
        let (mut receiver, leader) = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let now = Instant::now();
            if let Some(entry) = state.entries.get(client_id)
                && entry.until > now
            {
                let answer = entry.answer.clone();
                state.touch(client_id);
                return answer.map(|d| (d, Outcome::Cached));
            }
            if let Some(waiting) = state.inflight.get(client_id) {
                (waiting.clone(), false)
            } else {
                if state.active >= knobs.max_concurrent
                    || state.per_host.get(host).copied().unwrap_or(0) >= knobs.max_per_host
                {
                    return Err(Outcome::Busy);
                }
                let window = state.window.entry(host.to_owned()).or_default();
                while window.front().is_some_and(|at| now.duration_since(*at) >= WINDOW) {
                    window.pop_front();
                }
                if window.len() >= knobs.per_host_per_minute {
                    return Err(Outcome::Busy);
                }
                window.push_back(now);
                state.active += 1;
                *state.per_host.entry(host.to_owned()).or_default() += 1;
                let (sender, receiver) = watch::channel(None);
                state.inflight.insert(client_id.to_owned(), receiver.clone());
                self.spawn_fetch(client_id, host, knobs, policy, sender);
                (receiver, true)
            }
        };
        let answer = loop {
            if let Some(answer) = receiver.borrow_and_update().clone() {
                break answer;
            }
            if receiver.changed().await.is_err() {
                break Err(Outcome::FetchFailed);
            }
        };
        let fresh = if leader { Outcome::Ok } else { Outcome::Cached };
        answer.map(|d| (d, fresh))
    }

    /// Starts the one fetch of `client_id` on its own task, so a cancelled request never leaves
    /// its waiters without an answer.
    fn spawn_fetch(
        &self,
        client_id: &str,
        host: &str,
        knobs: &DocumentFetch,
        policy: Option<Policy>,
        sender: watch::Sender<Option<Answer>>,
    ) {
        self.fetches.fetch_add(1, Ordering::SeqCst);
        let egress = self.egress.clone();
        let state = self.state.clone();
        let (client_id, host, knobs, port) = (client_id.to_owned(), host.to_owned(), knobs.clone(), self.port);
        tokio::spawn(async move {
            let (answer, keep) = match policy {
                Some(policy) => fetch(&egress, &policy, &client_id, &host, &knobs, port).await,
                None => (Err(Outcome::FetchFailed), knobs.negative),
            };
            let answer = answer.map(Arc::new);
            {
                let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
                state.inflight.remove(&client_id);
                state.release(&host);
                if !keep.is_zero() {
                    state.insert(&client_id, answer.clone(), Instant::now() + keep, knobs.entries);
                }
            }
            let _ = sender.send(Some(answer));
        });
    }
}

/// One fetch (C8): `GET <client_id>`, `Accept: application/json`, no redirect, no cookie, the
/// timeout and the body cap; then C9's checks. The answer and how long to keep it.
async fn fetch(
    egress: &Egress,
    policy: &Policy,
    client_id: &str,
    host: &str,
    knobs: &DocumentFetch,
    port: Option<u16>,
) -> (Result<Document, Outcome>, Duration) {
    let failed = |outcome| (Err(outcome), knobs.negative);
    let Ok(mut target) = Url::parse(client_id) else {
        return failed(Outcome::Invalid);
    };
    if let Some(port) = port {
        let _ = target.set_port(Some(port));
    }
    let request = Request::get(target).header(ACCEPT, HeaderValue::from_static("application/json"));
    let limits = Limits {
        connect: knobs.timeout,
        total: knobs.timeout,
        max_body: knobs.max_bytes,
    };
    let started = Instant::now();
    let sent = egress.send(policy, request, limits).await;
    crate::metrics::client_document_fetch(started.elapsed().as_secs_f64());
    let response = match sent {
        Ok(response) => response,
        Err(error) => {
            tracing::info!(client = %log_id(client_id), code = error.code(), "client document fetch failed");
            return failed(Outcome::FetchFailed);
        }
    };
    if response.status != http::StatusCode::OK || !json_media_type(&response.headers) {
        return failed(Outcome::FetchFailed);
    }
    match document(client_id, host, &response.body) {
        Ok(document) => (Ok(document), freshness(&response.headers, knobs.cache_max)),
        Err(reason) => {
            tracing::info!(client = %log_id(client_id), reason, "client document refused");
            failed(Outcome::Invalid)
        }
    }
}

/// `application/json` or a `+json` type, parameters ignored.
fn json_media_type(headers: &HeaderMap) -> bool {
    headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(';').next().unwrap_or("").trim().to_ascii_lowercase())
        .is_some_and(|t| t == "application/json" || (t.starts_with("application/") && t.ends_with("+json")))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;
    use crate::clients::{Client, redirect_allowed};

    const ID: &str = "https://agent.example.test/oauth/client.json";
    const HOST: &str = "agent.example.test";

    fn body(extra: Value) -> Vec<u8> {
        let mut doc = json!({
            "client_id": ID,
            "client_name": "Acme Agent",
            "redirect_uris": ["https://agent.example.test/cb", "http://127.0.0.1:3000/cb"],
        });
        for (k, v) in extra.as_object().unwrap() {
            if v.is_null() {
                doc.as_object_mut().unwrap().remove(k);
            } else {
                doc[k] = v.clone();
            }
        }
        serde_json::to_vec(&doc).unwrap()
    }

    /// C7: the shape of a URL client's id.
    #[test]
    fn client_id_shape() {
        assert_eq!(shape(ID).as_deref(), Some(HOST));
        assert_eq!(shape("https://a.example.test/x").as_deref(), Some("a.example.test"));
        let long = format!("https://a.example.test/{}", "x".repeat(MAX_CLIENT_ID_CHARS - 23));
        assert_eq!(long.len(), MAX_CLIENT_ID_CHARS);
        assert!(shape(&long).is_some());
        assert!(shape(&format!("{long}x")).is_none());
        assert!(is_url_client(ID));
        assert!(!is_url_client("kca_0123"));
    }

    /// C7: every refused spelling.
    #[test]
    fn refusal_vectors() {
        for id in [
            "http://agent.example.test/c",
            "HTTPS://agent.example.test/c",
            "https://agent.example.test",
            "https://agent.example.test/",
            "https://Agent.example.test/c",
            "https://agent.example.test./c",
            "https://localhost/c",
            "https://app.localhost/c",
            "https://single/c",
            "https://127.0.0.1/c",
            "https://[::1]/c",
            "https://user@agent.example.test/c",
            "https://agent.example.test:443/c",
            "https://agent.example.test:8443/c",
            "https://agent.example.test/c?x=1",
            "https://agent.example.test/c#f",
            "https://agent.example.test/a/../c",
            "https://agent.example.test/./c",
            "https://agent.example.test/a%2fb",
            "https://agent.example.test/a%5Cb",
            "https://agent.example.test/a%2E%2E/b",
            "https://agent.example.test/a\\b",
            "https://agent.example.test/a b",
            "https://-a.example.test/c",
            "https://a..example.test/c",
        ] {
            assert!(shape(id).is_none(), "{id}");
            assert_eq!(admit(id, true, &[], &[]), Err(Outcome::Invalid), "{id}");
        }
    }

    /// C7: a URL client is never read from `identity.clients` (which refuses `:` and `/`) or
    /// from connected apps (`kca_…`): its id cannot be stored there.
    #[test]
    fn never_resolved_from_clients_or_apps() {
        let mut client: Client = serde_json::from_value(json!({
            "clientId": "c", "name": "C", "type": "public", "redirectRule": "exact",
            "redirectUris": ["https://x.test/cb"], "scopes": ["openid"],
            "accessTokenTtlSeconds": 900, "idTokenTtlSeconds": 900,
        }))
        .unwrap();
        client.client_id = ID.to_owned();
        assert!(!crate::clients::problems(&[client]).is_empty());
        let value = json!([{
            "clientId": ID, "name": "C", "type": "public", "redirectRule": "exact",
            "redirectUris": ["https://x.test/cb"], "scopes": ["openid"],
            "accessTokenTtlSeconds": 900, "idTokenTtlSeconds": 900,
        }]);
        assert!(crate::clients::usable(&value).is_empty());
        assert!(!ID.starts_with(crate::clients::RESERVED_CLIENT_PREFIX));
    }

    /// C7, C17: the setting and both host lists.
    #[test]
    fn admit_checks_setting_and_hosts() {
        let s = |v: &[&str]| v.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
        assert_eq!(admit(ID, true, &[], &[]).as_deref(), Ok(HOST));
        assert_eq!(admit(ID, false, &[], &[]), Err(Outcome::Disabled));
        assert!(admit(ID, true, &s(&["*.example.test"]), &[]).is_ok());
        assert!(admit(ID, true, &s(&[HOST]), &s(&["*.example.test"])).is_ok());
        assert_eq!(admit(ID, true, &s(&["example.test"]), &[]), Err(Outcome::NotAllowed));
        assert_eq!(
            admit(ID, true, &s(&["*.example.test"]), &s(&["other.test"])),
            Err(Outcome::NotAllowed)
        );
        assert!(!host_allowed("example.test", &s(&["*.example.test"])));
        assert!(!host_allowed("badexample.test", &s(&["*.example.test"])));
    }

    /// C9: the document's checks.
    #[test]
    fn document_checks() {
        let ok = document(ID, HOST, &body(json!({}))).unwrap();
        assert_eq!(ok.client_name, "Acme Agent");
        assert_eq!(ok.redirect_uris.len(), 2);
        let trimmed = document(ID, HOST, &body(json!({"client_name": "  Acme  "}))).unwrap();
        assert_eq!(trimmed.client_name, "Acme");
        assert!(document(ID, HOST, &body(json!({"token_endpoint_auth_method": "none"}))).is_ok());
        assert!(
            document(
                ID,
                HOST,
                &body(json!({"grant_types": ["authorization_code", "refresh_token"]}))
            )
            .is_ok()
        );
        assert!(document(ID, HOST, &body(json!({"response_types": ["code"]}))).is_ok());
        for bad in [
            json!({"client_id": "https://agent.example.test/other"}),
            json!({"client_id": format!("{ID}/")}),
            json!({"client_id": null}),
            json!({"client_name": null}),
            json!({"client_name": "   "}),
            json!({"client_name": "x".repeat(101)}),
            json!({"client_name": "a\u{7}b"}),
            json!({"redirect_uris": []}),
            json!({"redirect_uris": null}),
            json!({"redirect_uris": (0..11).map(|i| format!("https://agent.example.test/{i}")).collect::<Vec<_>>()}),
            json!({"redirect_uris": ["https://agent.example.test/cb", "https://agent.example.test/cb"]}),
            json!({"redirect_uris": ["https://evil.test/cb"]}),
            json!({"redirect_uris": ["com.example.app:/cb"]}),
            json!({"token_endpoint_auth_method": "private_key_jwt"}),
            json!({"token_endpoint_auth_method": "client_secret_basic"}),
            json!({"grant_types": ["refresh_token"]}),
            json!({"grant_types": []}),
            json!({"grant_types": "authorization_code"}),
            json!({"grant_types": ["authorization_code", 7]}),
            json!({"response_types": ["token"]}),
        ] {
            assert!(document(ID, HOST, &body(bad.clone())).is_err(), "{bad}");
        }
        assert!(document(ID, HOST, b"[]").is_err());
        assert!(document(ID, HOST, b"not json").is_err());
    }

    /// C9: unknown and ignored members change nothing.
    #[test]
    fn unknown_members_ignored() {
        let doc = document(
            ID,
            HOST,
            &body(json!({
                "logo_uri": "https://tracker.test/pixel.png",
                "jwks_uri": "https://agent.example.test/jwks",
                "scope": "openid api",
                "contacts": ["a@example.test"],
                "x-anything": {"deep": true},
            })),
        )
        .unwrap();
        assert_eq!(doc, document(ID, HOST, &body(json!({}))).unwrap());
    }

    /// C9 (amendment 2026-12-02): a grant kn-identity does not offer is ignored, never refused.
    /// Claude's client document lists `jwt-bearer`; the client is still built with the code and
    /// refresh grants only. A list without `authorization_code` is still refused.
    #[test]
    fn unsupported_grant_types_ignored() {
        let claude = json!({"grant_types": [
            "authorization_code",
            "refresh_token",
            "urn:ietf:params:oauth:grant-type:jwt-bearer",
        ]});
        let doc = document(ID, HOST, &body(claude)).unwrap();
        assert_eq!(doc, document(ID, HOST, &body(json!({}))).unwrap());
        let extra = document(
            ID,
            HOST,
            &body(json!({"grant_types": ["authorization_code", "client_credentials", "x-never-heard-of"]})),
        )
        .unwrap();
        assert_eq!(extra, doc);
        let client = client_of(&doc, HOST, 600);
        assert_eq!(client.client_type, ClientType::Public);
        assert!(
            client.token_endpoint_auth_methods.is_empty(),
            "no client_credentials or jwt-bearer"
        );
        assert!(client.refresh_tokens && !client.device_grant && !client.api_access);
        for bad in [
            json!({"grant_types": ["refresh_token", "urn:ietf:params:oauth:grant-type:jwt-bearer"]}),
            json!({"grant_types": ["urn:ietf:params:oauth:grant-type:jwt-bearer"]}),
        ] {
            assert_eq!(
                document(ID, HOST, &body(bad.clone())).unwrap_err(),
                "grant_types lacks authorization_code",
                "{bad}"
            );
        }
    }

    /// C9: `client_uri` is kept only on the client's own site.
    #[test]
    fn client_uri_shown_only_on_same_site() {
        let on = |uri: &str| {
            document(ID, HOST, &body(json!({"client_uri": uri})))
                .unwrap()
                .client_uri
        };
        assert_eq!(
            on("https://agent.example.test/about").as_deref(),
            Some("https://agent.example.test/about")
        );
        assert!(on("https://docs.agent.example.test/").is_some());
        assert!(on("https://evil.test/").is_none());
        assert!(on("http://agent.example.test/").is_none());
        assert!(on("https://example.test/").is_none());
    }

    /// C10: same host or a subdomain of it, on a label boundary.
    #[test]
    fn redirect_same_host_or_subdomain() {
        assert!(redirect_uri_allowed(HOST, "https://agent.example.test/cb"));
        assert!(redirect_uri_allowed(HOST, "https://app.agent.example.test/cb?x=1"));
        assert!(!redirect_uri_allowed(HOST, "https://xagent.example.test/cb"));
        assert!(!redirect_uri_allowed(HOST, "https://example.test/cb"));
        assert!(!redirect_uri_allowed(HOST, "http://agent.example.test/cb"));
        assert!(!redirect_uri_allowed(HOST, "https://agent.example.test/cb#f"));
        assert!(!redirect_uri_allowed(HOST, "https://u@agent.example.test/cb"));
        assert!(!redirect_uri_allowed(HOST, "https://Agent.example.test/cb"));
        assert!(!redirect_uri_allowed(HOST, "com.example:/cb"));
        let registered = vec!["https://agent.example.test/cb".to_owned()];
        assert!(redirect_matches(&registered, "https://agent.example.test/cb"));
        assert!(!redirect_matches(&registered, "https://agent.example.test/cb/"));
        assert!(!redirect_matches(&registered, "https://agent.example.test/cb?x=1"));
    }

    /// C10 (Q2 narrowed): a sibling subdomain never vouches for another.
    #[test]
    fn sibling_subdomain_is_refused() {
        let host = "a.pages.example.test";
        assert!(!redirect_uri_allowed(host, "https://b.pages.example.test/cb"));
        assert!(!redirect_uri_allowed(host, "https://pages.example.test/cb"));
        assert!(redirect_uri_allowed(host, "https://x.a.pages.example.test/cb"));
    }

    /// C10: a loopback redirect URI matches on any port; its host, path and query must be equal.
    #[test]
    fn loopback_port_varies() {
        let registered = vec!["http://127.0.0.1:3000/cb".to_owned(), "http://[::1]/cb".to_owned()];
        assert!(redirect_matches(&registered, "http://127.0.0.1:51234/cb"));
        assert!(redirect_matches(&registered, "http://127.0.0.1/cb"));
        assert!(redirect_matches(&registered, "http://[::1]:9/cb"));
        assert!(!redirect_matches(&registered, "http://127.0.0.1:3000/other"));
        assert!(!redirect_matches(&registered, "http://127.0.0.1:3000/cb?x=1"));
        assert!(!redirect_matches(&registered, "http://localhost:3000/cb"));
        assert!(!redirect_matches(&registered, "https://127.0.0.1:3000/cb"));
        assert!(is_loopback_redirect("http://localhost:1/cb"));
        assert!(!is_loopback_redirect("https://agent.example.test/cb"));
    }

    /// C10 (Q3): `localhost` is loopback only for a URL client; a connected app's rule still
    /// takes literal addresses only.
    #[test]
    fn localhost_only_for_url_clients() {
        assert!(redirect_uri_allowed(HOST, "http://localhost:8080/cb"));
        let doc = document(ID, HOST, &body(json!({"redirect_uris": ["http://localhost/cb"]}))).unwrap();
        let client = client_of(&doc, HOST, 900);
        assert!(redirect_allowed(&client, "acme", "http://localhost:41000/cb"));
        assert!(!redirect_allowed(&client, "acme", "http://127.0.0.1:41000/cb"));
        let mut app = crate::consent::tests::app_client(ClientType::Public, true);
        app.redirect_uris = vec!["http://localhost/cb".into()];
        if let Some(link) = app.app.as_mut() {
            link.loopback_any_port = true;
        }
        assert!(!redirect_allowed(&app, "acme", "http://localhost:41000/cb"));
    }

    /// C7: what a URL client is.
    #[test]
    fn a_url_client_is_public_with_consent() {
        let doc = document(ID, HOST, &body(json!({}))).unwrap();
        let client = client_of(&doc, HOST, 600);
        assert_eq!(client.client_type, ClientType::Public);
        assert!(client.require_pkce && client.consent && client.refresh_tokens && client.browser_session_bound);
        assert!(client.scopes.is_empty() && client.app.is_none() && !client.first_party);
        assert_eq!(client.access_token_ttl_seconds, 600);
        assert_eq!(client.url.as_ref().map(|u| u.host.as_str()), Some(HOST));
    }

    /// C8: the freshness clamp.
    #[test]
    fn freshness_clamp() {
        let max = Duration::from_secs(3_600);
        let with = |v: &str| {
            let mut h = HeaderMap::new();
            h.insert(CACHE_CONTROL, HeaderValue::from_str(v).unwrap());
            freshness(&h, max)
        };
        assert_eq!(freshness(&HeaderMap::new(), max), DEFAULT_FRESHNESS);
        assert_eq!(with("max-age=10"), MIN_FRESHNESS);
        assert_eq!(with("public, max-age=600"), Duration::from_secs(600));
        assert_eq!(with("max-age=999999"), max);
        assert_eq!(with("no-store, max-age=600"), MIN_FRESHNESS);
        assert_eq!(
            freshness(&HeaderMap::new(), Duration::from_secs(120)),
            Duration::from_secs(120)
        );
    }

    /// C16: no log line holds a `client_id`'s path (a capturing subscriber).
    #[test]
    fn client_id_path_never_logged() {
        use std::io::Write;

        #[derive(Clone, Default)]
        struct Sink(Arc<Mutex<Vec<u8>>>);
        impl Write for Sink {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let sink = Sink::default();
        let writer = sink.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || writer.clone())
            .finish();
        let secret_path = "https://agent.example.test/users/u-12345/client.json";
        tracing::subscriber::with_default(subscriber, || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async {
                let documents = Documents::new(Egress::new(&kn_egress::Roots::webpki()).unwrap());
                let knobs = it::knobs();
                for enabled in [false, true] {
                    let _ = documents
                        .client(secret_path, enabled, &["other.test".into()], &[], &knobs, None, 900)
                        .await;
                }
                let _ = documents.client(secret_path, true, &[], &[], &knobs, None, 900).await;
            });
            tracing::info!(client = %log_id(secret_path), "probe");
        });
        let logged = String::from_utf8(sink.0.lock().unwrap().clone()).unwrap();
        assert!(logged.contains("agent.example.test"), "{logged}");
        assert!(!logged.contains("u-12345"), "{logged}");
        assert_eq!(log_id("kca_x"), "kca_x");
        assert_eq!(log_id("https://bad host/x"), "https://…");
    }
}

#[cfg(test)]
pub(crate) mod it {
    //! The fetch against a local HTTPS stand-in (`stand-in.test`, kn-egress's test-only
    //! certificate), resolved to `127.0.0.1` and admitted by `…private-hosts`.

    #![allow(clippy::unwrap_used)]

    use std::net::{IpAddr, Ipv4Addr};
    use std::sync::Arc;

    use futures::future::BoxFuture;
    use rustls_pki_types::pem::PemObject;
    use rustls_pki_types::{CertificateDer, PrivateKeyDer};
    use serde_json::json;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    use super::*;

    const CERT: &[u8] =
        include_bytes!("../../../../../kn-sdk-rust/crates/kn-egress/tests/fixtures/localhost.test-only.pem");
    const KEY: &[u8] =
        include_bytes!("../../../../../kn-sdk-rust/crates/kn-egress/tests/fixtures/localhost-key.test-only.pem");
    const HOST: &str = "stand-in.test";

    pub(crate) fn knobs() -> DocumentFetch {
        DocumentFetch {
            private_hosts: Vec::new(),
            timeout: Duration::from_millis(3_000),
            max_bytes: 5_120,
            cache_max: Duration::from_secs(3_600),
            negative: Duration::from_secs(30),
            entries: 10_000,
            max_concurrent: 50,
            max_per_host: 4,
            per_host_per_minute: 60,
        }
    }

    struct Loopback;
    impl kn_egress::Lookup for Loopback {
        fn lookup(&self, _host: String, _port: u16) -> BoxFuture<'static, std::io::Result<Vec<IpAddr>>> {
            Box::pin(async { Ok(vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]) })
        }
    }

    /// What the stand-in answers: a raw HTTP response, after a delay.
    type Responder = Arc<dyn Fn(&str) -> String + Send + Sync>;

    struct StandIn {
        port: u16,
        hits: Arc<AtomicUsize>,
    }

    fn ok(path: &str, extra: &str) -> String {
        let body = json!({
            "client_id": format!("https://{HOST}{path}"),
            "client_name": "Acme Agent",
            "redirect_uris": [format!("https://{HOST}/cb")],
        })
        .to_string();
        http(200, "application/json", extra, &body)
    }

    fn http(status: u16, media: &str, extra: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status} X\r\ncontent-type: {media}\r\ncontent-length: {}\r\nconnection: close\r\n{extra}\r\n{body}",
            body.len()
        )
    }

    async fn stand_in(delay: Duration, respond: Responder) -> StandIn {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let config =
            rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    CertificateDer::pem_slice_iter(CERT).collect::<Result<_, _>>().unwrap(),
                    PrivateKeyDer::from_pem_slice(KEY).unwrap(),
                )
                .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let hits = Arc::new(AtomicUsize::new(0));
        let counted = hits.clone();
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else { return };
                let (acceptor, respond, counted) = (acceptor.clone(), respond.clone(), counted.clone());
                tokio::spawn(async move {
                    let Ok(mut tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let mut buf = Vec::new();
                    let mut chunk = [0_u8; 4096];
                    loop {
                        let Ok(n) = tls.read(&mut chunk).await else { return };
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    counted.fetch_add(1, Ordering::SeqCst);
                    let head = String::from_utf8_lossy(&buf).into_owned();
                    let path = head.split(' ').nth(1).unwrap_or_default().to_owned();
                    tokio::time::sleep(delay).await;
                    let _ = tls.write_all(respond(&path).as_bytes()).await;
                    let _ = tls.shutdown().await;
                });
            }
        });
        StandIn { port, hits }
    }

    fn documents(port: u16) -> Documents {
        let egress = Egress::new(&crate::testing::test_idp_roots())
            .unwrap()
            .with_lookup(Loopback);
        Documents::new(egress).on_port(port)
    }

    /// `net.egress.*`'s test defaults (`denied-cidrs` holds `127.0.0.0/8`) with `allowed`
    /// as `net.egress.allowed-hosts` and `private` as `…private-hosts`.
    fn values(allowed: &[String], private: &[String]) -> crate::settings::Values {
        crate::settings::tests::values_with(&[
            ("net.egress.allowed-hosts", json!(allowed)),
            ("identity.client-metadata-documents.private-hosts", json!(private)),
        ])
    }

    fn id(path: &str) -> String {
        format!("https://{HOST}{path}")
    }

    async fn get(documents: &Documents, port: u16, path: &str, knobs: &DocumentFetch) -> Result<Client, Outcome> {
        let private = vec![format!("{HOST}:{port}")];
        let values = values(&[], &private);
        let policy = values.document_egress_policy(&values.document_fetch().private_hosts);
        documents.client(&id(path), true, &[], &[], knobs, policy, 900).await
    }

    fn always(answer: fn(&str) -> String) -> Responder {
        Arc::new(answer)
    }

    /// C8: the fetch is one guarded `GET` and yields the client.
    #[tokio::test]
    async fn fetch_goes_through_egress() {
        let server = stand_in(Duration::ZERO, always(|p| ok(p, ""))).await;
        let documents = documents(server.port);
        let client = get(&documents, server.port, "/client", &knobs()).await.unwrap();
        assert_eq!(client.name, "Acme Agent");
        assert_eq!(client.url.unwrap().host, HOST);
        assert_eq!((server.hits.load(Ordering::SeqCst), documents.fetches()), (1, 1));
    }

    /// C8: a private address is refused without `…private-hosts`.
    #[tokio::test]
    async fn private_address_is_refused() {
        let server = stand_in(Duration::ZERO, always(|p| ok(p, ""))).await;
        let documents = documents(server.port);
        let values = values(&[], &[]);
        let policy = values.document_egress_policy(&values.document_fetch().private_hosts);
        let answer = documents.client(&id("/c"), true, &[], &[], &knobs(), policy, 900).await;
        assert_eq!(answer.unwrap_err(), Outcome::FetchFailed);
        assert_eq!(server.hits.load(Ordering::SeqCst), 0);
    }

    /// C8: `net.egress.allowed-hosts`, which lets an operator's private destination skip
    /// `denied-cidrs`, is never an exception for the document fetch.
    #[tokio::test]
    async fn allowed_hosts_exception_is_not_used() {
        let server = stand_in(Duration::ZERO, always(|p| ok(p, ""))).await;
        let documents = documents(server.port);
        let values = values(&[format!("{HOST}:{}", server.port)], &[]);
        assert!(values.egress_policy().is_some());
        let policy = values.document_egress_policy(&values.document_fetch().private_hosts);
        let answer = documents.client(&id("/c"), true, &[], &[], &knobs(), policy, 900).await;
        assert_eq!(answer.unwrap_err(), Outcome::FetchFailed);
        assert_eq!(server.hits.load(Ordering::SeqCst), 0);
    }

    /// C8: `…private-hosts` admits the test stack's host.
    #[tokio::test]
    async fn private_hosts_setting_admits_the_test_host() {
        let server = stand_in(Duration::ZERO, always(|p| ok(p, ""))).await;
        let documents = documents(server.port);
        assert!(get(&documents, server.port, "/c", &knobs()).await.is_ok());
        assert_eq!(server.hits.load(Ordering::SeqCst), 1);
    }

    /// C8: a redirect is not followed, and only `200` with a JSON type is a document.
    #[tokio::test]
    async fn no_redirect_followed() {
        let server = stand_in(
            Duration::ZERO,
            always(|path| match path {
                "/moved" => http(302, "application/json", "location: /c\r\n", "{}"),
                "/created" => {
                    let body = json!({"client_id": id("/created"), "client_name": "A", "redirect_uris": [format!("https://{HOST}/cb")]});
                    http(201, "application/json", "", &body.to_string())
                }
                "/html" => http(200, "text/html", "", "<html></html>"),
                "/problem" => {
                    let body = json!({"client_id": id("/problem"), "client_name": "A", "redirect_uris": [format!("https://{HOST}/cb")]});
                    http(200, "application/problem+json", "", &body.to_string())
                }
                p => ok(p, ""),
            }),
        )
        .await;
        let documents = documents(server.port);
        for path in ["/moved", "/created", "/html"] {
            assert_eq!(
                get(&documents, server.port, path, &knobs()).await.unwrap_err(),
                Outcome::FetchFailed,
                "{path}"
            );
        }
        assert!(get(&documents, server.port, "/problem", &knobs()).await.is_ok());
        assert_eq!(server.hits.load(Ordering::SeqCst), 4);
    }

    /// C8: the body cap and the timeout fail the client.
    #[tokio::test]
    async fn cap_and_timeout() {
        let big = stand_in(
            Duration::ZERO,
            always(|p| {
                let body = json!({"client_id": id(p), "client_name": "A", "redirect_uris": [format!("https://{HOST}/cb")], "pad": "x".repeat(6_000)});
                http(200, "application/json", "", &body.to_string())
            }),
        )
        .await;
        let capped = documents(big.port);
        assert_eq!(
            get(&capped, big.port, "/c", &knobs()).await.unwrap_err(),
            Outcome::FetchFailed
        );
        let slow = stand_in(Duration::from_millis(1_500), always(|p| ok(p, ""))).await;
        let timed = documents(slow.port);
        let mut fast = knobs();
        fast.timeout = Duration::from_millis(500);
        let started = Instant::now();
        assert_eq!(
            get(&timed, slow.port, "/c", &fast).await.unwrap_err(),
            Outcome::FetchFailed
        );
        assert!(started.elapsed() < Duration::from_millis(1_400));
    }

    /// C8: a valid document is kept for its clamped `max-age`: a second lookup fetches nothing.
    #[tokio::test]
    async fn cache_clamps_max_age() {
        let server = stand_in(Duration::ZERO, always(|p| ok(p, "cache-control: max-age=5\r\n"))).await;
        let documents = documents(server.port);
        get(&documents, server.port, "/c", &knobs()).await.unwrap();
        get(&documents, server.port, "/c", &knobs()).await.unwrap();
        assert_eq!(server.hits.load(Ordering::SeqCst), 1);
        let until = {
            let state = documents.state.lock().unwrap();
            state.entries[&id("/c")].until
        };
        let kept = until.saturating_duration_since(Instant::now());
        assert!(kept > Duration::from_secs(55) && kept <= MIN_FRESHNESS, "{kept:?}");
    }

    /// C8: a failure is remembered for `negative-cache-seconds`; 0 remembers nothing.
    #[tokio::test]
    async fn negative_cache() {
        let server = stand_in(Duration::ZERO, always(|_| http(404, "application/json", "", "{}"))).await;
        let documents = documents(server.port);
        for _ in 0..3 {
            assert_eq!(
                get(&documents, server.port, "/c", &knobs()).await.unwrap_err(),
                Outcome::FetchFailed
            );
        }
        assert_eq!(server.hits.load(Ordering::SeqCst), 1);
        let mut none = knobs();
        none.negative = Duration::ZERO;
        for _ in 0..2 {
            assert!(get(&documents, server.port, "/d", &none).await.is_err());
        }
        assert_eq!(server.hits.load(Ordering::SeqCst), 3);
    }

    /// C8: at most `cache-entries`, least recently used out.
    #[tokio::test]
    async fn cache_is_bounded() {
        let server = stand_in(Duration::ZERO, always(|p| ok(p, ""))).await;
        let documents = documents(server.port);
        let mut small = knobs();
        small.entries = 2;
        get(&documents, server.port, "/a", &small).await.unwrap();
        get(&documents, server.port, "/b", &small).await.unwrap();
        get(&documents, server.port, "/a", &small).await.unwrap();
        get(&documents, server.port, "/c", &small).await.unwrap();
        assert_eq!(documents.state.lock().unwrap().entries.len(), 2);
        assert_eq!(server.hits.load(Ordering::SeqCst), 3);
        get(&documents, server.port, "/a", &small).await.unwrap();
        assert_eq!(server.hits.load(Ordering::SeqCst), 3, "/a was used last, /b went out");
        get(&documents, server.port, "/b", &small).await.unwrap();
        assert_eq!(server.hits.load(Ordering::SeqCst), 4);
    }

    /// C8: concurrent lookups of one URL share one fetch.
    #[tokio::test]
    async fn single_flight_per_url() {
        let server = stand_in(Duration::from_millis(300), always(|p| ok(p, ""))).await;
        let documents = Arc::new(documents(server.port));
        let mut tasks = tokio::task::JoinSet::new();
        for _ in 0..8 {
            let (documents, port) = (documents.clone(), server.port);
            tasks.spawn(async move { get(&documents, port, "/c", &knobs()).await.is_ok() });
        }
        while let Some(ok) = tasks.join_next().await {
            assert!(ok.unwrap());
        }
        assert_eq!(server.hits.load(Ordering::SeqCst), 1);
    }

    /// C8: over `max-concurrent-fetches` or `max-concurrent-per-host` is `busy`, nothing fetched.
    #[tokio::test]
    async fn concurrency_caps_are_busy() {
        let server = stand_in(Duration::from_millis(400), always(|p| ok(p, ""))).await;
        for (global, per_host) in [(1, 4), (50, 1)] {
            let documents = Arc::new(documents(server.port));
            let mut capped = knobs();
            capped.max_concurrent = global;
            capped.max_per_host = per_host;
            let first = {
                let (documents, port, capped) = (documents.clone(), server.port, capped.clone());
                tokio::spawn(async move { get(&documents, port, "/one", &capped).await })
            };
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert_eq!(
                get(&documents, server.port, "/two", &capped).await.unwrap_err(),
                Outcome::Busy
            );
            assert!(first.await.unwrap().is_ok());
            assert_eq!(documents.fetches(), 1);
            assert!(get(&documents, server.port, "/two", &capped).await.is_ok());
        }
    }

    /// C8: over `per-host-fetches-per-minute` (cache misses only) is `busy`.
    #[tokio::test]
    async fn per_host_rate_is_busy() {
        let server = stand_in(Duration::ZERO, always(|p| ok(p, ""))).await;
        let documents = documents(server.port);
        let mut rated = knobs();
        rated.per_host_per_minute = 2;
        get(&documents, server.port, "/a", &rated).await.unwrap();
        get(&documents, server.port, "/b", &rated).await.unwrap();
        get(&documents, server.port, "/a", &rated).await.unwrap();
        assert_eq!(
            get(&documents, server.port, "/c", &rated).await.unwrap_err(),
            Outcome::Busy
        );
        assert_eq!(server.hits.load(Ordering::SeqCst), 2);
    }

    /// C7, C8: off or outside `allowed-hosts`, nothing is fetched.
    #[tokio::test]
    async fn never_fetched_when_disabled_or_not_allowed() {
        let server = stand_in(Duration::ZERO, always(|p| ok(p, ""))).await;
        let documents = documents(server.port);
        let private = vec![format!("{HOST}:{}", server.port)];
        let values = values(&[], &private);
        let policy = || values.document_egress_policy(&private);
        let c = id("/c");
        let other = vec!["other.test".to_owned()];
        assert_eq!(
            documents
                .client(&c, false, &[], &[], &knobs(), policy(), 900)
                .await
                .unwrap_err(),
            Outcome::Disabled
        );
        assert_eq!(
            documents
                .client(&c, true, &other, &[], &knobs(), policy(), 900)
                .await
                .unwrap_err(),
            Outcome::NotAllowed
        );
        assert_eq!(
            documents
                .client(&c, true, &[], &other, &knobs(), policy(), 900)
                .await
                .unwrap_err(),
            Outcome::NotAllowed
        );
        assert_eq!((server.hits.load(Ordering::SeqCst), documents.fetches()), (0, 0));
    }
}
