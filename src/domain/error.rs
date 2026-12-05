use thiserror::Error;

/// Errors raised by pure domain rules.
///
/// These are deliberately free of I/O context: transport and persistence
/// failures are wrapped by the layers above.
#[derive(Debug, Error)]
pub enum DomainError {
    #[error("invalid work id `{0}`: expected RJ/VJ/BJ prefix followed by digits")]
    InvalidWorkId(String),

    #[error("invalid RJ code `{0}`: expected digits after the `RJ` prefix")]
    InvalidRjCode(String),

    #[error("invalid recover record: {0}")]
    InvalidRecoverRecord(String),
}

pub type Result<T> = std::result::Result<T, DomainError>;
