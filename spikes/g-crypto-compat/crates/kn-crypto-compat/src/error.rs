use thiserror::Error;

/// Every failure is opaque on purpose: callers treat all of them as "not valid".
#[derive(Debug, Error, PartialEq, Eq)]
pub enum CryptoError {
    #[error("not in the expected format: {0}")]
    Format(&'static str),
    #[error("invalid base64")]
    Base64,
    #[error("invalid hex")]
    Hex,
    #[error("key is not usable: {0}")]
    Key(&'static str),
    #[error("authentication failed")]
    Auth,
    #[error("unsupported: {0}")]
    Unsupported(&'static str),
}

pub type Result<T> = std::result::Result<T, CryptoError>;
