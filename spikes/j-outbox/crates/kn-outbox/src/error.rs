#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Db(#[from] kn_db::DbError),
    #[error(transparent)]
    Envelope(#[from] crate::envelope::EnvelopeError),
    #[error("nats: {0}")]
    Nats(String),
    #[error("lease lost for item {seq}")]
    LeaseLost { seq: i64 },
    #[error("config: {0}")]
    Config(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    pub fn nats(e: impl std::fmt::Display) -> Self {
        Self::Nats(e.to_string())
    }
}
