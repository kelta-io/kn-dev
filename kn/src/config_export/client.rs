//! The HTTP half of `kn config export`: one bounded POST with a bearer token.

use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use super::ExportFailure;

const TOKEN_VARIABLE: &str = "KN_API_TOKEN";
const EXPORTS_PATH: &str = "/api/admin/config/exports";
const MEDIA_TYPE: &str = "application/vnd.api+json";
/// A token file is a token, not a document.
const MAX_TOKEN_BYTES: u64 = 16_384;

/// The token, from `file` or `KN_API_TOKEN`.
pub(super) fn token(file: Option<&Path>) -> Result<String, ExportFailure> {
    let token = match file {
        Some(file) => read_token_file(file)?,
        None => std::env::var(TOKEN_VARIABLE).map_err(|_| ExportFailure::Token("KN_API_TOKEN is not set"))?,
    };
    let token = token.trim_end_matches(['\r', '\n']);
    if token.is_empty() {
        return Err(ExportFailure::Token("the API token is empty"));
    }
    Ok(token.to_owned())
}

#[cfg(unix)]
fn read_token_file(file: &Path) -> Result<String, ExportFailure> {
    use std::io::Read as _;
    use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};

    let unreadable = || ExportFailure::Token("the token file cannot be read");
    let opened = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
        .open(file)
        .map_err(|_| unreadable())?;
    let metadata = opened.metadata().map_err(|_| unreadable())?;
    if !metadata.is_file() || metadata.mode() & 0o077 != 0 {
        return Err(ExportFailure::Token(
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
fn read_token_file(_: &Path) -> Result<String, ExportFailure> {
    Err(ExportFailure::Token("a token file is not supported on this platform"))
}

/// The URL of the operation below `base`.
fn url(base: &str) -> Result<reqwest::Url, ExportFailure> {
    let joined = format!("{}{EXPORTS_PATH}", base.trim_end_matches('/'));
    let url = reqwest::Url::parse(&joined).map_err(|_| ExportFailure::Api("the base URL is not a URL".to_owned()))?;
    if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() || url.password().is_some() {
        return Err(ExportFailure::Api(
            "the base URL must be http or https, without credentials".to_owned(),
        ));
    }
    Ok(url)
}

/// POSTs `body`; the whole request ends within `deadline` and the answer stops at `limit` bytes.
pub(super) fn post(
    base: &str,
    token: &str,
    body: &Value,
    deadline: Duration,
    limit: usize,
) -> Result<Vec<u8>, ExportFailure> {
    let url = url(base)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| ExportFailure::Api("the client could not start".to_owned()))?;
    runtime.block_on(async {
        tokio::time::timeout(deadline, exchange(url, token, body, deadline, limit))
            .await
            .map_err(|_| ExportFailure::Api("the request passed its deadline".to_owned()))?
    })
}

async fn exchange(
    url: reqwest::Url,
    token: &str,
    body: &Value,
    deadline: Duration,
    limit: usize,
) -> Result<Vec<u8>, ExportFailure> {
    // A redirect would carry the token somewhere the operator did not name.
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(deadline)
        .build()
        .map_err(|_| ExportFailure::Api("the client could not start".to_owned()))?;
    let unreachable = |_| ExportFailure::Api("the API cannot be reached".to_owned());
    let mut response = client
        .post(url)
        .bearer_auth(token)
        .header(reqwest::header::ACCEPT, MEDIA_TYPE)
        .header(reqwest::header::CONTENT_TYPE, MEDIA_TYPE)
        .body(body.to_string())
        .send()
        .await
        .map_err(unreachable)?;
    let status = response.status();
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(unreachable)? {
        if bytes.len() + chunk.len() > limit {
            return Err(ExportFailure::Api("the answer is too large".to_owned()));
        }
        bytes.extend_from_slice(&chunk);
    }
    if status != reqwest::StatusCode::OK {
        return Err(ExportFailure::Api(refusal(status, &bytes)));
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
        let joined = url("https://edge.example.com/acme/").unwrap();
        assert_eq!(joined.path(), "/acme/api/admin/config/exports");
        assert!(url("https://user:pw@edge.example.com/acme").is_err());
        assert!(url("file:///etc").is_err());
    }

    #[test]
    fn a_refusal_names_only_status_and_code() {
        let body = br#"{"errors":[{"code":"EXPORT_LIMIT_EXCEEDED","detail":"profiles/secret name"}]}"#;
        let text = refusal(reqwest::StatusCode::SERVICE_UNAVAILABLE, body);
        assert_eq!(text, "the API answered 503 EXPORT_LIMIT_EXCEEDED");
    }
}
