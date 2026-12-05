use thiserror::Error;

#[derive(Debug, Error)]
pub enum ServiceError {
    #[error("network error: {0}")]
    Network(String),

    #[error("asmr.one returned an error: {0}")]
    Api(String),

    #[error("authentication failed: {0}")]
    Auth(String),

    #[error("download failed: {0}")]
    Download(String),

    #[error("storage error: {0}")]
    Storage(#[from] crate::storage::error::StorageError),

    #[error("domain error: {0}")]
    Domain(#[from] crate::domain::error::DomainError),

    #[error("io error at `{path}`: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
}

pub type Result<T> = std::result::Result<T, ServiceError>;
