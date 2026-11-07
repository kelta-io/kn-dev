//! The HTTP half of `kn config`: one bounded request, with a bearer token on the API.

use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use super::ConfigFailure;

const TOKEN_VARIABLE: &str = "KN_API_TOKEN";
const MEDIA_TYPE: &str = "application/vnd.api+json";
/// A token file is a token, not a document.
const MAX_TOKEN_BYTES: u64 = 16_384;

/// The token, from `file` or `KN_API_TOKEN`.
pub(super) fn token(file: Option<&Path>) -> Result<String, ConfigFailure> {
    let token = match file {
        Some(file) => read_token_file(file)?,
        None => std::env::var(TOKEN_VARIABLE).map_err(|_| ConfigFailure::Token("KN_API_TOKEN is not set"))?,
    };
    let token = token.trim_end_matches(['\r', '\n']);
    if token.is_empty() {
        return Err(ConfigFailure::Token("the API token is empty"));
    }
    Ok(token.to_owned())
}

#[cfg(unix)]
fn read_token_file(file: &Path) -> Result<String, ConfigFailure> {
    use std::io::Read as _;
    use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};

    let unreadable = || ConfigFailure::Token("the token file cannot be read");
    let opened = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
        .open(file)
        .map_err(|_| unreadable())?;
    let metadata = opened.metadata().map_err(|_| unreadable())?;
    if !metadata.is_file() || metadata.mode() & 0o077 != 0 {
        return Err(ConfigFailure::Token(
            "the token file must be a regular file only its owner can read",
        ));
    }
    let mut token = String::new();
    opened
        .take(MAX_TOKEN_BYTES)
        .read_to_string(&mut token)
        .map_err(|_| unreadable())?;
    Ok(token)
}

#[cfg(not(unix))]
fn read_token_file(_: &Path) -> Result<String, ConfigFailure> {
    Err(ConfigFailure::Token("a token file is not supported on this platform"))
}

/// The URL of the operation `path` below `base`.
fn url(base: &str, path: &str) -> Result<reqwest::Url, ConfigFailure> {
    let joined = format!("{}{path}", base.trim_end_matches('/'));
    let url = reqwest::Url::parse(&joined).map_err(|_| ConfigFailure::Api("the base URL is not a URL".to_owned()))?;
    if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() || url.password().is_some() {
        return Err(ConfigFailure::Api(
            "the base URL must be http or https, without credentials".to_owned(),
        ));
    }
    Ok(url)
}

/// One API call: the operation, what it answers on success, and its bounds.
#[derive(Debug, Clone, Copy)]
pub(super) struct Call<'a> {
    pub(super) base: &'a str,
    pub(super) path: &'a str,
    pub(super) accepted: &'a [u16],
    pub(super) deadline: Duration,
    pub(super) limit: usize,
}

/// POSTs `body`; the whole request ends within the deadline and the answer stops at the limit.
pub(super) fn post(call: Call<'_>, token: &str, body: &Value) -> Result<Vec<u8>, ConfigFailure> {
    let url = url(call.base, call.path)?;
    within(call.deadline, async {
        let client = client(call.deadline)?;
        let request = client
            .post(url)
            .bearer_auth(token)
            .header(reqwest::header::ACCEPT, MEDIA_TYPE)
            .header(reqwest::header::CONTENT_TYPE, MEDIA_TYPE)
            .body(body.to_string());
        answer(request, call.accepted, call.limit).await
    })
}

/// A request to the issuer, which takes no token: `form` makes it a POST.
pub(super) fn issuer(
    url: &reqwest::Url,
    form: Option<String>,
    deadline: Duration,
    limit: usize,
) -> Result<Vec<u8>, ConfigFailure> {
    within(deadline, async {
        let client = client(deadline)?;
        let request = match form {
            Some(form) => client
                .post(url.clone())
                .header(reqwest::header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(form),
            None => client.get(url.clone()),
        };
        answer(
            request.header(reqwest::header::ACCEPT, "application/json"),
            &[200],
            limit,
        )
        .await
    })
}

fn within<T>(deadline: Duration, work: impl Future<Output = Result<T, ConfigFailure>>) -> Result<T, ConfigFailure> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| ConfigFailure::Api("the client could not start".to_owned()))?;
    runtime.block_on(async {
        tokio::time::timeout(deadline, work)
            .await
            .map_err(|_| ConfigFailure::Api("the request passed its deadline".to_owned()))?
    })
}

fn client(deadline: Duration) -> Result<reqwest::Client, ConfigFailure> {
    // A redirect would carry the token somewhere the operator did not name.
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(deadline)
        .build()
        .map_err(|_| ConfigFailure::Api("the client could not start".to_owned()))
}

async fn answer(request: reqwest::RequestBuilder, accepted: &[u16], limit: usize) -> Result<Vec<u8>, ConfigFailure> {
    let unreachable = |_| ConfigFailure::Api("the API cannot be reached".to_owned());
    let mut response = request.send().await.map_err(unreachable)?;
    let status = response.status();
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(unreachable)? {
        if bytes.len() + chunk.len() > limit {
            return Err(ConfigFailure::Api("the answer is too large".to_owned()));
        }
        bytes.extend_from_slice(&chunk);
    }
    if !accepted.contains(&status.as_u16()) {
        return Err(ConfigFailure::Api(refusal(status, &bytes)));
    }
    Ok(bytes)
}

/// The status and the code of a refusal: a `detail` may name an item.
fn refusal(status: reqwest::StatusCode, body: &[u8]) -> String {
    let document: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    match document["errors"][0]["code"].as_str() {
        Some(code) => format!("the API answered {} {code}", status.as_u16()),
        None => format!("the API answered {}", status.as_u16()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_join_and_refuse_credentials() {
        let joined = url("https://edge.example.com/acme/", "/api/admin/config/exports").unwrap();
        assert_eq!(joined.path(), "/acme/api/admin/config/exports");
        assert!(url("https://user:pw@edge.example.com/acme", "/x").is_err());
        assert!(url("file:///etc", "/x").is_err());
    }

    #[test]
    fn a_refusal_names_only_status_and_code() {
        let body = br#"{"errors":[{"code":"EXPORT_LIMIT_EXCEEDED","detail":"profiles/secret name"}]}"#;
        let text = refusal(reqwest::StatusCode::SERVICE_UNAVAILABLE, body);
        assert_eq!(text, "the API answered 503 EXPORT_LIMIT_EXCEEDED");
    }
}
