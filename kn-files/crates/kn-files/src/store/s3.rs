//! The S3 adapter of [`ObjectStore`] (kn-dev spec p6/04 C3, C8, C13): SigV4 over kn-files' own
//! `reqwest` client, path-style or virtual-host, every call within the connect and request
//! deadlines of `files.store.*-timeout-ms`. No redirect is followed; no retry inside a call.
//!
//! **Security path** (rule 10): the store credential signs every call here and every link; it is
//! a [`Secret`] and never leaves this module but as a signature.
use super::sigv4::{self, Credentials, Scope};
use super::{Head, Link, ObjectKey, ObjectStore, ObjectStream, StoreError};
use base64::Engine as _;
use bytes::Bytes;
use futures::future::BoxFuture;
use jiff::Timestamp;
use std::time::Duration;
use url::Url;

/// The service every signature names.
pub const SERVICE: &str = "s3";
/// The content type of every object (C8): the store never hands back a claimed type.
pub const OBJECT_TYPE: &str = "application/octet-stream";

/// What the adapter is built from: the platform's `files.store.*` settings and the credential.
pub struct S3Config {
    /// `files.store.endpoint`: the URL kn-files calls.
    pub endpoint: Url,
    /// `files.store.public-endpoint`: the URL links are signed for.
    pub public_endpoint: Url,
    /// `files.store.bucket`.
    pub bucket: String,
    /// `files.store.region`.
    pub region: String,
    /// `files.store.path-style`.
    pub path_style: bool,
    /// The access key of `files.store.credential`.
    pub credentials: Credentials,
    /// `files.store.connect-timeout-ms`.
    pub connect_timeout: Duration,
    /// `files.store.request-timeout-ms`.
    pub request_timeout: Duration,
}

impl std::fmt::Debug for S3Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("S3Config")
            .field("bucket", &self.bucket)
            .field("region", &self.region)
            .field("path_style", &self.path_style)
            .finish_non_exhaustive()
    }
}

/// The adapter.
pub struct S3Store {
    config: S3Config,
    http: reqwest::Client,
    /// The streamed download's client: the connect deadline and `request_timeout` as the idle
    /// deadline between chunks, no deadline on the whole body.
    stream_http: reqwest::Client,
}

impl std::fmt::Debug for S3Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("S3Store")
            .field("config", &self.config)
            .finish()
    }
}

/// The object URL of `key` below `base`: `{base}/{bucket}/{key}` path-style, else
/// `{scheme}://{bucket}.{host}/{key}`.
pub fn object_url(base: &Url, bucket: &str, path_style: bool, key: &str) -> Url {
    let mut url = base.clone();
    let prefix = base.path().trim_end_matches('/');
    if path_style {
        url.set_path(&format!("{prefix}/{bucket}/{key}"));
    } else {
        if let Some(host) = base.host_str() {
            let _ = url.set_host(Some(&format!("{bucket}.{host}")));
        }
        url.set_path(&format!("{prefix}/{key}"));
    }
    url.set_query(None);
    url.set_fragment(None);
    url
}

/// The S3 error code of an XML error body (`<Code>…</Code>`), or `""`.
fn error_code(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    text.split_once("<Code>")
        .and_then(|(_, rest)| rest.split_once("</Code>"))
        .map(|(code, _)| code.chars().take(64).collect())
        .unwrap_or_default()
}

fn transport(error: &reqwest::Error) -> StoreError {
    if error.is_timeout() {
        StoreError::Unavailable("timed out".to_owned())
    } else if error.is_connect() {
        StoreError::Unavailable("no connection".to_owned())
    } else {
        StoreError::Unavailable("transport error".to_owned())
    }
}

/// The largest error body read.
const MAX_ERROR_BYTES: usize = 4096;

async fn refused(response: reqwest::Response) -> StoreError {
    let status = response.status().as_u16();
    let body = read_capped(response, MAX_ERROR_BYTES)
        .await
        .unwrap_or_default();
    match status {
        404 => StoreError::NotFound,
        412 => StoreError::PreconditionFailed,
        _ => StoreError::Refused {
            status,
            code: error_code(&body),
        },
    }
}

async fn read_capped(mut response: reqwest::Response, cap: usize) -> Result<Bytes, StoreError> {
    let mut out = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| transport(&e))? {
        let room = cap.saturating_sub(out.len());
        out.extend_from_slice(&chunk[..chunk.len().min(room)]);
        if out.len() >= cap {
            break;
        }
    }
    Ok(Bytes::from(out))
}

fn header(response: &reqwest::Response, name: &str) -> Option<String> {
    response
        .headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
}

impl S3Store {
    /// The adapter over `config`.
    ///
    /// # Errors
    /// The HTTP client cannot be built.
    pub fn new(config: S3Config) -> Result<Self, reqwest::Error> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(config.connect_timeout)
            .timeout(config.request_timeout)
            .build()?;
        let stream_http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(config.connect_timeout)
            .read_timeout(config.request_timeout)
            .build()?;
        Ok(Self {
            config,
            http,
            stream_http,
        })
    }

    fn scope(&self) -> Scope<'_> {
        Scope {
            region: &self.config.region,
            service: SERVICE,
        }
    }

    fn call_url(&self, key: &ObjectKey) -> Url {
        object_url(
            &self.config.endpoint,
            &self.config.bucket,
            self.config.path_style,
            key.as_str(),
        )
    }

    fn link_url(&self, key: &ObjectKey) -> Url {
        object_url(
            &self.config.public_endpoint,
            &self.config.bucket,
            self.config.path_style,
            key.as_str(),
        )
    }

    async fn send(
        &self,
        method: reqwest::Method,
        key: &ObjectKey,
        headers: Vec<(String, String)>,
        body: Option<Bytes>,
    ) -> Result<reqwest::Response, StoreError> {
        self.send_with(&self.http, method, key, headers, body).await
    }

    async fn send_with(
        &self,
        http: &reqwest::Client,
        method: reqwest::Method,
        key: &ObjectKey,
        headers: Vec<(String, String)>,
        body: Option<Bytes>,
    ) -> Result<reqwest::Response, StoreError> {
        let url = self.call_url(key);
        let payload = body
            .as_deref()
            .map_or_else(|| sigv4::EMPTY_SHA256.to_owned(), sigv4::sha256_hex);
        let mut headers = headers;
        headers.push(("x-amz-content-sha256".to_owned(), payload.clone()));
        let signed = sigv4::sign_headers(
            method.as_str(),
            &url,
            &headers,
            &payload,
            &self.config.credentials,
            self.scope(),
            Timestamp::now(),
        );
        let mut request = http.request(method, url);
        // `host` and `content-length` are the client's own, equal to the signed values.
        for (name, value) in signed
            .into_iter()
            .filter(|(n, _)| n != "host" && n != "content-length")
        {
            request = request.header(name, value);
        }
        if let Some(body) = body {
            request = request.body(body);
        }
        request.send().await.map_err(|e| transport(&e))
    }
}

impl ObjectStore for S3Store {
    fn presign_put(
        &self,
        key: &ObjectKey,
        size: u64,
        sha256_b64: &str,
        ttl_seconds: u32,
        now: Timestamp,
    ) -> Link {
        let headers = vec![
            ("content-type".to_owned(), OBJECT_TYPE.to_owned()),
            ("content-length".to_owned(), size.to_string()),
            ("x-amz-checksum-sha256".to_owned(), sha256_b64.to_owned()),
            ("if-none-match".to_owned(), "*".to_owned()),
        ];
        let url = sigv4::presign(
            "PUT",
            &self.link_url(key),
            &headers,
            &[],
            &self.config.credentials,
            self.scope(),
            now,
            ttl_seconds,
        );
        Link {
            url,
            headers,
            expires_at: now + jiff::SignedDuration::from_secs(i64::from(ttl_seconds)),
        }
    }

    fn presign_get(
        &self,
        key: &ObjectKey,
        content_type: &str,
        disposition: &str,
        ttl_seconds: u32,
        now: Timestamp,
    ) -> Link {
        let query = vec![
            ("response-content-type".to_owned(), content_type.to_owned()),
            (
                "response-content-disposition".to_owned(),
                disposition.to_owned(),
            ),
        ];
        let url = sigv4::presign(
            "GET",
            &self.link_url(key),
            &[],
            &query,
            &self.config.credentials,
            self.scope(),
            now,
            ttl_seconds,
        );
        Link {
            url,
            headers: Vec::new(),
            expires_at: now + jiff::SignedDuration::from_secs(i64::from(ttl_seconds)),
        }
    }

    fn head<'a>(&'a self, key: &'a ObjectKey) -> BoxFuture<'a, Result<Head, StoreError>> {
        Box::pin(async move {
            let headers = vec![("x-amz-checksum-mode".to_owned(), "ENABLED".to_owned())];
            let response = self.send(reqwest::Method::HEAD, key, headers, None).await?;
            if !response.status().is_success() {
                return Err(refused(response).await);
            }
            let size = header(&response, "content-length")
                .and_then(|v| v.parse().ok())
                .ok_or_else(|| StoreError::Unavailable("no content length".to_owned()))?;
            let etag = header(&response, "etag")
                .ok_or_else(|| StoreError::Unavailable("no etag".to_owned()))?;
            Ok(Head {
                size,
                checksum_sha256: header(&response, "x-amz-checksum-sha256"),
                etag,
            })
        })
    }

    fn get_range<'a>(
        &'a self,
        key: &'a ObjectKey,
        len: u64,
        if_match: &'a str,
    ) -> BoxFuture<'a, Result<Bytes, StoreError>> {
        Box::pin(async move {
            let last = len.saturating_sub(1);
            let headers = vec![
                ("range".to_owned(), format!("bytes=0-{last}")),
                ("if-match".to_owned(), if_match.to_owned()),
            ];
            let response = self.send(reqwest::Method::GET, key, headers, None).await?;
            if !response.status().is_success() {
                return Err(refused(response).await);
            }
            read_capped(response, usize::try_from(len).unwrap_or(usize::MAX)).await
        })
    }

    fn get_stream<'a>(
        &'a self,
        key: &'a ObjectKey,
    ) -> BoxFuture<'a, Result<ObjectStream, StoreError>> {
        Box::pin(async move {
            let response = self
                .send_with(
                    &self.stream_http,
                    reqwest::Method::GET,
                    key,
                    Vec::new(),
                    None,
                )
                .await?;
            if !response.status().is_success() {
                return Err(refused(response).await);
            }
            let size = response
                .content_length()
                .ok_or_else(|| StoreError::Unavailable("no Content-Length".to_owned()))?;
            let body = futures::stream::unfold(Some(response), |response| async move {
                let mut response = response?;
                match response.chunk().await {
                    Ok(Some(chunk)) => Some((Ok(chunk), Some(response))),
                    Ok(None) => None,
                    Err(e) => Some((Err(std::io::Error::other(transport(&e))), None)),
                }
            });
            Ok(ObjectStream {
                size,
                body: Box::pin(body),
            })
        })
    }

    fn get_stream_version<'a>(
        &'a self,
        key: &'a ObjectKey,
        etag: &'a str,
    ) -> BoxFuture<'a, Result<ObjectStream, StoreError>> {
        Box::pin(async move {
            let response = self
                .send_with(
                    &self.stream_http,
                    reqwest::Method::GET,
                    key,
                    vec![("if-match".to_owned(), etag.to_owned())],
                    None,
                )
                .await?;
            if !response.status().is_success() {
                return Err(refused(response).await);
            }
            if header(&response, "etag").as_deref() != Some(etag) {
                return Err(StoreError::PreconditionFailed);
            }
            let size = response
                .content_length()
                .ok_or_else(|| StoreError::Unavailable("no Content-Length".to_owned()))?;
            let body = futures::stream::unfold(Some(response), |response| async move {
                let mut response = response?;
                match response.chunk().await {
                    Ok(Some(chunk)) => Some((Ok(chunk), Some(response))),
                    Ok(None) => None,
                    Err(e) => Some((Err(std::io::Error::other(transport(&e))), None)),
                }
            });
            Ok(ObjectStream {
                size,
                body: Box::pin(body),
            })
        })
    }

    fn delete<'a>(&'a self, key: &'a ObjectKey) -> BoxFuture<'a, Result<(), StoreError>> {
        Box::pin(async move {
            let response = self
                .send(reqwest::Method::DELETE, key, Vec::new(), None)
                .await?;
            if response.status().is_success() {
                return Ok(());
            }
            match refused(response).await {
                StoreError::NotFound => Ok(()),
                other => Err(other),
            }
        })
    }

    fn put_immutable<'a>(
        &'a self,
        key: &'a ObjectKey,
        body: Bytes,
        checksum_b64: &'a str,
    ) -> BoxFuture<'a, Result<(), StoreError>> {
        Box::pin(async move {
            let headers = vec![
                ("content-type".to_owned(), OBJECT_TYPE.to_owned()),
                ("content-length".to_owned(), body.len().to_string()),
                ("x-amz-checksum-sha256".to_owned(), checksum_b64.to_owned()),
                ("if-none-match".to_owned(), "*".to_owned()),
            ];
            let response = self
                .send(reqwest::Method::PUT, key, headers, Some(body))
                .await?;
            if response.status().is_success() {
                Ok(())
            } else {
                Err(refused(response).await)
            }
        })
    }
}

/// The base64 of a SHA-256 digest given as lowercase hex (the attachment's `sha256`).
pub fn checksum_b64(sha256_hex: &str) -> Option<String> {
    let bytes: Option<Vec<u8>> = (0..sha256_hex.len())
        .step_by(2)
        .map(|i| {
            sha256_hex
                .get(i..i + 2)
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
        })
        .collect();
    let bytes = bytes.filter(|b| b.len() == 32)?;
    Some(base64::engine::general_purpose::STANDARD.encode(bytes))
}

#[cfg(test)]
mod tests;
