use std::fmt::Display;

/// One error type for the spike: every NATS / KV / serde failure is carried as text with the
/// operation that failed. Production code would keep the kinds apart (thiserror per adapter).
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{op}: {msg}")]
    Nats { op: &'static str, msg: String },
    #[error("{op} timed out after {ms} ms")]
    Timeout { op: &'static str, ms: u64 },
    #[error("revision conflict on {key}")]
    Conflict { key: String },
    #[error("serde: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn nats<E: Display>(op: &'static str) -> impl FnOnce(E) -> Error {
    move |e| Error::Nats {
        op,
        msg: e.to_string(),
    }
}

/// Runs `fut` under an enforced timeout (ROADMAP rule 8: every remote call has one).
pub async fn with_timeout<T, F>(op: &'static str, timeout: std::time::Duration, fut: F) -> Result<T>
where
    F: std::future::Future<Output = Result<T>>,
{
    match tokio::time::timeout(timeout, fut).await {
        Ok(r) => r,
        Err(_) => Err(Error::Timeout {
            op,
            ms: timeout.as_millis() as u64,
        }),
    }
}
