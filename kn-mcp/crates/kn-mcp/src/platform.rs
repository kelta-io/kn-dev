//! The platform's API as kn-mcp sees it: one request at a time, with the call's delegated token
//! (kn-dev spec p5/14 C11, C13, C18). [`Api`] is the seam the catalog, the tools and the resources
//! read through; [`Platform`] implements it on `kn-module`'s [`PlatformClient`], which holds the
//! token and sends it only to `api_base`'s origin: `{api_base}/{slug}/api/…`; for an operation of
//! kn-identity, the tenant's issuer as that origin serves it, through `issuer_request` (kn-dev spec
//! p8/06 R18); for a module route, `GET {api_base}/{slug}/modules/<id>/…` through `module_get` and
//! `module_bytes` (kn-dev spec p8/05 C9). It follows no redirect and gives up at the least of `KN_MODULE_API_TIMEOUT_MS` and the time
//! left before the route call's deadline.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use futures::future::BoxFuture;
use http::{Method, StatusCode};
use kn_module::client::ModuleBytes;
use kn_module::{Answer, ClientError, PlatformClient};
use serde_json::Value;

/// Where an [`ApiCall`]'s segments start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Base {
    /// Below `/{slug}/api/`.
    #[default]
    Api,
    /// Below the tenant's issuer, `{issuer base}/{slug}/`: kn-identity's routes (spec p8/06 R18).
    /// The client adds the issuer base's path or `Host` and refuses a path under `modules/`.
    Issuer,
    /// Below `/{slug}/modules/`: the first segment is the module id, the rest its route's path
    /// (kn-dev spec p8/05 C9). `GET` only: the client sends no other method there.
    Module,
}

/// One request below `/{slug}/api/` (or where its [`Base`] says).
#[derive(Clone, Debug, PartialEq)]
pub struct ApiCall {
    /// The method.
    pub method: Method,
    /// Where the segments start.
    pub base: Base,
    /// The path segments after `api/` (or after the slug), each percent-encoded when sent.
    pub segments: Vec<String>,
    /// The query pairs, in order.
    pub query: Vec<(String, String)>,
    /// A JSON:API document to send.
    pub body: Option<Value>,
}

impl ApiCall {
    /// `GET` of `segments` with `query`.
    pub fn get(segments: &[&str], query: Vec<(String, String)>) -> Self {
        Self::new(Method::GET, segments, query, None)
    }

    /// `method` of `segments` with `query` and `body`.
    pub fn new(
        method: Method,
        segments: &[&str],
        query: Vec<(String, String)>,
        body: Option<Value>,
    ) -> Self {
        Self {
            method,
            base: Base::Api,
            segments: segments.iter().map(|s| (*s).to_owned()).collect(),
            query,
            body,
        }
    }
}

/// Why a request has no document.
#[derive(Clone, Debug, PartialEq)]
pub enum ApiError {
    /// The platform answered a `4xx` or `5xx` (or a `3xx`: no redirect is followed) with its
    /// JSON:API error objects.
    Api {
        /// The status.
        status: StatusCode,
        /// Its `errors`, empty when it had none.
        errors: Vec<Value>,
    },
    /// The deadline passed (C18).
    Timeout,
    /// The connection failed.
    Unavailable,
    /// The answer is over the client's cap.
    TooLarge,
    /// The answer is not a JSON document.
    Answer,
}

impl From<ClientError> for ApiError {
    fn from(error: ClientError) -> Self {
        match error {
            ClientError::Api { status, errors } => Self::Api { status, errors },
            ClientError::Timeout => Self::Timeout,
            ClientError::TooLarge => Self::TooLarge,
            ClientError::Transport(_) | ClientError::Request(_) => Self::Unavailable,
            ClientError::Answer(_) | ClientError::Link => Self::Answer,
            // kn-mcp sends no `If-Match` through the SDK; the platform's answer, as it was.
            ClientError::Stale => Self::Api {
                status: StatusCode::CONFLICT,
                errors: vec![
                    serde_json::json!({"status": "409", "code": kn_module::client::STALE_WRITE}),
                ],
            },
        }
    }
}

/// The platform's API.
pub trait Api: Send + Sync {
    /// Sends `call`: the answer's document, [`Value::Null`] for an empty `2xx`.
    fn send<'a>(&'a self, call: ApiCall) -> BoxFuture<'a, Result<Value, ApiError>>;

    /// Sends `call`, a [`Base::Module`] `GET` whose success is not JSON (a file's bytes, kn-dev
    /// spec p8/05 C5): the bytes, at most `max_bytes`, and the answer's `Content-Type`. This
    /// default has no bytes to give.
    ///
    /// # Errors
    /// [`ApiError`]; over `max_bytes` is [`ApiError::TooLarge`].
    fn bytes<'a>(
        &'a self,
        call: ApiCall,
        max_bytes: usize,
    ) -> BoxFuture<'a, Result<ModuleBytes, ApiError>> {
        let _ = (call, max_bytes);
        Box::pin(async { Err(ApiError::Answer) })
    }

    /// Sends `call` and returns the whole answer, a `4xx` or `5xx` included (kn-dev spec p8/08
    /// R15: `kn-module`'s `request_answer_within`), reading at most `max_bytes` of it (kn-dev spec
    /// p8/37 R19d). This default derives it from [`Api::send`], with no headers and no bound:
    /// [`Platform`] answers the platform's own.
    ///
    /// # Errors
    /// [`ApiError`] other than [`ApiError::Api`]: no answer.
    fn answer<'a>(
        &'a self,
        call: ApiCall,
        max_bytes: usize,
    ) -> BoxFuture<'a, Result<Answer, ApiError>> {
        let _ = max_bytes;
        Box::pin(async move { answered(self.send(call).await, StatusCode::OK) })
    }
}

/// A sent request as a whole answer: a success is `ok`, a refusal the platform's status and
/// errors.
fn answered(sent: Result<Value, ApiError>, ok: StatusCode) -> Result<Answer, ApiError> {
    let (status, body) = match sent {
        Ok(body) => (ok, (!body.is_null()).then_some(body)),
        Err(ApiError::Api { status, errors }) => {
            (status, Some(serde_json::json!({"errors": errors})))
        }
        Err(other) => return Err(other),
    };
    Ok(Answer {
        status,
        etag: None,
        location: None,
        content_type: None,
        body,
    })
}

/// An [`Api`] that knows how long its call waited for the platform and whether it sent anything
/// but a `GET` (kn-dev spec p8/37 R10, R24).
pub struct Observed<'a> {
    api: &'a dyn Api,
    wrote: AtomicBool,
    waits: Mutex<Waits>,
}

/// The requests running now, since when at least one is, and the time before that.
#[derive(Default)]
struct Waits {
    running: usize,
    since: Option<Instant>,
    spent: Duration,
}

impl<'a> Observed<'a> {
    /// `api`, observed from now.
    pub fn new(api: &'a dyn Api) -> Self {
        Self {
            api,
            wrote: AtomicBool::new(false),
            waits: Mutex::default(),
        }
    }

    /// The API itself, for the catalog's parts: their time is counted by their own source.
    pub fn inner(&self) -> &'a dyn Api {
        self.api
    }

    /// Whether a request other than a `GET` was sent: such a call is never decided again.
    pub fn wrote(&self) -> bool {
        self.wrote.load(Ordering::Relaxed)
    }

    /// The time at least one request was waited for.
    pub fn spent(&self) -> Duration {
        self.waits().spent
    }

    fn waits(&self) -> MutexGuard<'_, Waits> {
        self.waits.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn start(&self, call: &ApiCall) -> Waiting<'_> {
        if call.method != Method::GET {
            self.wrote.store(true, Ordering::Relaxed);
        }
        let mut waits = self.waits();
        waits.running += 1;
        waits.since.get_or_insert_with(Instant::now);
        drop(waits);
        Waiting(&self.waits)
    }
}

/// One running request of an [`Observed`]: ended when dropped, so a cancelled one ends too.
struct Waiting<'a>(&'a Mutex<Waits>);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        let mut waits = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        waits.running = waits.running.saturating_sub(1);
        if waits.running == 0
            && let Some(since) = waits.since.take()
        {
            waits.spent += since.elapsed();
        }
    }
}

impl Api for Observed<'_> {
    fn send<'a>(&'a self, call: ApiCall) -> BoxFuture<'a, Result<Value, ApiError>> {
        Box::pin(async move {
            let _waiting = self.start(&call);
            self.api.send(call).await
        })
    }

    fn bytes<'a>(
        &'a self,
        call: ApiCall,
        max_bytes: usize,
    ) -> BoxFuture<'a, Result<ModuleBytes, ApiError>> {
        Box::pin(async move {
            let _waiting = self.start(&call);
            self.api.bytes(call, max_bytes).await
        })
    }

    fn answer<'a>(
        &'a self,
        call: ApiCall,
        max_bytes: usize,
    ) -> BoxFuture<'a, Result<Answer, ApiError>> {
        Box::pin(async move {
            let _waiting = self.start(&call);
            self.api.answer(call, max_bytes).await
        })
    }
}

/// [`Api`] on a route call's [`PlatformClient`]: the caller's delegated token on an acting route.
pub struct Platform<'call>(pub PlatformClient<'call>);

impl Api for Platform<'_> {
    fn send<'a>(&'a self, call: ApiCall) -> BoxFuture<'a, Result<Value, ApiError>> {
        Box::pin(async move {
            match call.base {
                Base::Api => {
                    let segments: Vec<&str> = call.segments.iter().map(String::as_str).collect();
                    self.0
                        .request(call.method, &segments, &call.query, call.body.as_ref())
                        .await
                }
                Base::Issuer => {
                    self.0
                        .issuer_request(
                            call.method,
                            &encoded_path(&call.segments),
                            &call.query,
                            call.body.as_ref(),
                        )
                        .await
                }
                Base::Module => {
                    let (module, path) = module_path(&call)?;
                    self.0.module_get(module, &path, &call.query).await
                }
            }
            .map_err(ApiError::from)
        })
    }

    fn bytes<'a>(
        &'a self,
        call: ApiCall,
        max_bytes: usize,
    ) -> BoxFuture<'a, Result<ModuleBytes, ApiError>> {
        Box::pin(async move {
            let (module, path) = module_path(&call)?;
            self.0
                .module_bytes(module, &path, &call.query, max_bytes)
                .await
                .map_err(ApiError::from)
        })
    }

    fn answer<'a>(
        &'a self,
        call: ApiCall,
        max_bytes: usize,
    ) -> BoxFuture<'a, Result<Answer, ApiError>> {
        Box::pin(async move {
            let segments: Vec<&str> = call.segments.iter().map(String::as_str).collect();
            // A computation (kn-dev spec p11/03 R8): its document goes with the request, and the
            // client's own bound holds the answer, which the caller sizes to `max_bytes`.
            if call.body.is_some() {
                return answered(
                    self.0
                        .request(call.method, &segments, &call.query, call.body.as_ref())
                        .await
                        .map_err(ApiError::from),
                    StatusCode::CREATED,
                );
            }
            self.0
                .request_answer_within(call.method, &segments, &call.query, max_bytes)
                .await
                .map_err(ApiError::from)
        })
    }
}

/// The module id and the encoded route path of a [`Base::Module`] `GET` (kn-dev spec p8/05 C9);
/// another base or method is refused before any request.
fn module_path(call: &ApiCall) -> Result<(&str, String), ClientError> {
    match call.segments.split_first() {
        Some((module, rest)) if call.base == Base::Module && call.method == Method::GET => {
            let path = if rest.is_empty() {
                String::new()
            } else {
                encoded_path(rest)
            };
            Ok((module.as_str(), path))
        }
        _ => Err(ClientError::Request(
            "a module route is read with GET only".into(),
        )),
    }
}

/// The path of `segments`, each percent-encoded as one path segment (`/` and `\\`
/// included, so a value never adds a segment; the client refuses an encoded separator).
pub fn encoded_path(segments: &[String]) -> String {
    let Ok(mut url) = url::Url::parse("http://x/") else {
        return String::new();
    };
    if let Ok(mut path) = url.path_segments_mut() {
        path.clear().extend(segments);
    }
    url.path().to_owned()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Spec p8/06 R18: each segment is encoded on its own.
    #[test]
    fn encoded_path_encodes_each_segment() {
        let segments = ["connected-app-grants".to_owned(), "a b/c".to_owned()];
        assert_eq!(encoded_path(&segments), "/connected-app-grants/a%20b%2Fc");
    }
}
